package veldtest

import gen.probe.probe.BasicClient
import gen.probe.probe.Busy
import gen.probe.probe.Change
import gen.probe.probe.ChangeRequest
import gen.probe.probe.Colour
import gen.probe.probe.CreateRequest
import gen.probe.probe.FindRequest
import gen.probe.probe.Item
import gen.probe.probe.KeyedClient
import gen.probe.probe.LimitedPostRequest
import gen.probe.probe.ProbeClient
import gen.probe.probe.ReadRequest
import gen.probe.probe.RemoveRequest
import gen.probe.probe.ReplaceRequest
import gen.probe.probe.SaveRequest
import gen.probe.runtime.CallOptions
import gen.probe.runtime.Cancel
import gen.probe.runtime.ClientOptions
import gen.probe.runtime.Credentials
import gen.probe.runtime.IfMatch
import gen.probe.runtime.Json
import gen.probe.runtime.ResponseInfo
import gen.probe.runtime.VeldHttpError
import gen.probe.runtime.VeldTransportError
import gen.probe.veld.PreconditionFailed
import gen.probe.veld.TooManyRequests
import java.time.Instant
import java.util.UUID
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicInteger
import kotlin.concurrent.thread

/** What the client sends, byte by byte, and what it does with every kind of bad answer. */
object Transport {
    private const val ITEM = """{"id":"a","n":1,"colour":"red"}"""

    /** `HttpURLConnection` of a JVM knows no PATCH, that of Android does, and Java 11 has another client. */
    private val sendsPatch = "okhttp" in javaClass.name || System.getProperty("java.vm.name") == "Dalvik" ||
        System.getProperty("java.specification.version").toDouble() >= 11

    private fun client(url: String) = ProbeClient(ClientOptions(url, bearer = { "good" }))

    @JvmStatic
    fun main(args: Array<String>) {
        requests()
        headers()
        versions()
        otherAuth()
        answers()
        notRepeated()
        times()
        cancelled()
        limits()
        threads()
        println("transport ok")
    }

    private fun requests() = Stub { seen, socket ->
        when {
            seen.method == "DELETE" -> socket.reply(204)
            seen.target.startsWith("/probe/find") -> socket.reply(200, "[$ITEM]")
            else -> socket.reply(200, ITEM, "ETag" to "\"7\"")
        }
    }.use { stub ->
        val client = client("${stub.url}/")
        if (!sendsPatch) {
            val e = thrown<VeldTransportError>("PATCH before Java 11") { client.changeBlocking(ChangeRequest("a", Change())) }
            check("PATCH" in e.cause?.message.orEmpty(), "it says why: ${e.cause}")
            equal(0, stub.seen.size, "nothing is sent")
        }
        val change = Change(n = 3)
        await { if (sendsPatch) client.change(ChangeRequest("a/b ü?", change)) else client.replace(ReplaceRequest("a/b ü?", change)) }
        stub.seen.last().let {
            equal(if (sendsPatch) "PATCH" else "PUT", it.method, "the method")
            equal("/probe/a%2Fb%20%C3%BC%3F", it.target, "an escaped path")
            equal("""{"n":3}""", it.body, "the body of a change")
            equal("Bearer good", it.headers["authorization"], "the token")
            equal("application/json", it.headers["content-type"], "the type of the body")
            equal("application/json", it.headers["accept"], "what is accepted")
            equal(null, it.headers["transfer-encoding"], "not chunked")
        }
        val item = client.createBlocking(CreateRequest(Change(note = "é")))
        equal(Item("a", 1, Colour.RED), item, "the answer")
        equal("""{"note":"é"}""", stub.seen.last().body, "UTF-8")
        client.removeBlocking(RemoveRequest("x"))
        equal("DELETE" to "", stub.seen.last().let { it.method to it.body }, "DELETE has no body")
        val trace = UUID.fromString("AAAAAAAA-0000-4000-8000-000000000000")
        client.replaceBlocking(ReplaceRequest("x", Change(), trace))
        equal("aaaaaaaa-0000-4000-8000-000000000000", stub.seen.last().headers["x-trace"], "a header parameter")
        equal("{}", stub.seen.last().body, "an empty object")
        client.findBlocking(FindRequest("1+1=2&", listOf("a", "b,c"), true, Instant.parse("2024-01-02T03:04:05.120Z")))
        equal(
            "/probe/find?deep=true&many=a&many=b%2Cc&q=1%2B1%3D2%26&since=2024-01-02T03%3A04%3A05.12Z",
            stub.seen.last().target,
            "the query, sorted",
        )
    }

    private fun headers() = Stub { _, socket -> socket.reply(200, ITEM, "ETag" to "\"7\"", "X-Many" to "1", "X-Many" to "2") }.use { stub ->
        val client = ProbeClient(ClientOptions(stub.url, headers = { mapOf("X-App" to "one", "X-Both" to "client") }))
        var info: ResponseInfo? = null
        client.readBlocking(ReadRequest("a"), CallOptions(headers = mapOf("x-both" to "call")) { info = it })
        val sent = stub.seen.last().headers
        equal(listOf("one", "call", null), listOf(sent["x-app"], sent["x-both"], sent["authorization"]), "headers")
        equal("\"7\"", info?.etag, "the ETag")
        equal("1, 2", info?.headers?.get("x-many")?.split(", ")?.sorted()?.joinToString(", "), "a repeated header")
    }

    /** `If-Match`, the key of a repeatable call, and the `ETag` of an answer that comes back as the next version. */
    private fun versions() {
        val id = UUID.fromString("00000000-0000-4000-8000-000000000001")
        Stub { _, socket -> socket.reply(200, """{"id":"$id","revision":"8"}""", "ETag" to "\"8\"") }.use { stub ->
            val client = client(stub.url)
            var info: ResponseInfo? = null
            val first = SaveRequest(id, Change(1), ifMatch = IfMatch.version(7), idempotencyKey = "k-1")
            equal(8L, client.saveBlocking(first, CallOptions(onResponse = { info = it })).revision, "the new version")
            stub.seen.last().headers.let {
                equal("\"7\"" to "k-1", it["if-match"] to it["idempotency-key"], "the version and the key")
            }
            client.saveBlocking(first.copy(ifMatch = IfMatch.etag(checkNotNull(info?.etag)), idempotencyKey = null))
            stub.seen.last().headers.let {
                equal("\"8\"" to null, it["if-match"] to it["idempotency-key"], "the version of the answer")
            }
            client.saveBlocking(first.copy(ifMatch = IfMatch.ANY))
            equal("*", stub.seen.last().headers["if-match"], "any version")
        }
        val stale = """{"type":"${PreconditionFailed.sig}","title":"PreconditionFailed","status":412,"operation":null,"data":{"expected":"7","actual":"8"}}"""
        Stub { _, socket -> socket.reply(412, stale) }.use { stub ->
            val e = thrown<PreconditionFailed>("a stale version") { client(stub.url).saveBlocking(SaveRequest(id, Change())) }
            equal(7L to 8L, e.data.expected to e.data.actual, "the versions")
        }
    }

    private fun otherAuth() = Stub { _, socket -> socket.reply(200, ITEM) }.use { stub ->
        BasicClient(ClientOptions(stub.url, basic = { Credentials("ada", "pässword") })).whoBlocking()
        equal("Basic YWRhOnDDpHNzd29yZA==", stub.seen.last().headers["authorization"], "basic")
        KeyedClient(ClientOptions(stub.url, apiKey = { "k1" })).whoBlocking()
        equal("k1", stub.seen.last().headers["x-key"], "an API key")
        check("pässword" !in Credentials("ada", "pässword").toString(), "a password is not printed")
    }

    private fun problem(status: Int, data: String): String =
        """{"type":"${Busy.sig}","title":"Busy","status":$status,"operation":null,"data":$data}"""

    private fun answers() {
        val answers = mapOf<String, Pair<Int, String>>(
            "empty" to (200 to ""),
            "html" to (200 to "<html>"),
            "shape" to (200 to """{"id":1,"n":1}"""),
            "enum" to (200 to """{"id":"a","n":1,"colour":"blue"}"""),
            "gateway" to (502 to "\"down\""),
            "page" to (502 to "<html>"),
            "busy" to (409 to problem(409, """{"why":"because"}""")),
            "bad-busy" to (409 to problem(409, """{"why":1}""")),
            "redirect" to (302 to ""),
        )
        Stub { seen, socket ->
            val (status, body) = answers.getValue(seen.target.substringAfterLast('/'))
            socket.reply(status, body, "Location" to "/probe/empty")
        }.use { stub ->
            val read = { id: String -> client(stub.url).readBlocking(ReadRequest(id)) }
            for (id in listOf("empty", "html", "shape", "enum", "page")) {
                val e = thrown<VeldTransportError>(id) { read(id) }
                check(e.message.orEmpty().startsWith("GET /probe/{id}"), "the route, not the value: ${e.message}")
            }
            equal("$.id", thrown<VeldTransportError>("issues") { read("shape") }.issues.single().path, "an issue")
            val gateway = thrown<VeldHttpError>("gateway") { read("gateway") }
            equal(502 to Json.of("down"), gateway.status to gateway.body, "an answer of something in between")
            val busy = thrown<Busy>("busy") { read("busy") }
            equal("because", busy.data.why, "data")
            check(busy.op.orEmpty().contains("Probe.read@"), "an operation the server left out")
            equal(409, thrown<VeldHttpError>("data that does not fit") { read("bad-busy") }.status, "status")
            val before = stub.seen.size
            equal(302, thrown<VeldHttpError>("a redirect") { read("redirect") }.status, "status")
            equal(before + 1, stub.seen.size, "a redirect is not followed")
            check(thrown<VeldTransportError>("refused") { client("http://127.0.0.1:1").readBlocking(ReadRequest("a")) }.cause != null, "the cause")
        }
        for (url in listOf("", "api.example.com", "ftp://x")) {
            thrown<IllegalArgumentException>("the address `$url`") { client(url) }
        }
    }

    /** A request whose connection drops is a failure, never sent twice. */
    private fun notRepeated() = Stub { _, _ -> }.use { stub ->
        val client = client(stub.url)
        for ((what, call) in mapOf<String, () -> Any>(
            "POST" to { client.createBlocking(CreateRequest(Change(1))) },
            "PATCH" to { client.changeBlocking(ChangeRequest("a", Change(1))) },
            "PUT" to { client.replaceBlocking(ReplaceRequest("a", Change(1))) },
        ).filterKeys { sendsPatch || it != "PATCH" }) {
            val before = stub.seen.size
            thrown<VeldTransportError>("$what without an answer") { call() }
            equal(before + 1, stub.seen.size, "$what is sent once")
        }
    }

    private fun times() = Stub { seen, socket ->
        if (seen.target.endsWith("drip")) {
            // The headers and half the body, then silence: the time covers the whole answer.
            socket.getOutputStream().write("HTTP/1.1 200 OK\r\ncontent-length: 100\r\n\r\n{".toByteArray())
            socket.getOutputStream().flush()
        }
        Thread.sleep(3_000)
    }.use { stub ->
        val client = client(stub.url)
        fun timed(what: String, limit: String, call: () -> Unit) {
            val start = System.nanoTime()
            val e = thrown<VeldTransportError>(what, call)
            check(e.message.orEmpty().endsWith("timed out after $limit ms"), "$what: ${e.message}")
            check(System.nanoTime() - start < 2_000_000_000, "$what took too long")
        }
        timed("the @timeout of the contract", "300") { client.slowBlocking() }
        timed("the option of a call", "150") { client.slowBlocking(CallOptions(timeoutMillis = 150)) }
        timed("a slow body", "200") { client.readBlocking(ReadRequest("drip"), CallOptions(timeoutMillis = 200)) }
        if (sendsPatch) timed("a slow PATCH", "200") { client.changeBlocking(ChangeRequest("a", Change()), CallOptions(timeoutMillis = 200)) }
        val hurried = ProbeClient(ClientOptions(stub.url, timeoutMillis = 100))
        timed("the option of the client", "100") { await { hurried.slow() } }
    }

    private fun cancelled() = Stub { _, _ -> Thread.sleep(5_000) }.use { stub ->
        val client = client(stub.url)
        for (call in listOf<(CallOptions) -> Unit>(
            { client.readBlocking(ReadRequest("a"), it) },
            { options -> await { if (sendsPatch) client.change(ChangeRequest("a", Change()), options) else client.create(CreateRequest(Change()), options) } },
        )) {
            val cancel = Cancel()
            val before = stub.seen.size
            thread {
                eventually("the request arrives") { stub.seen.size > before }
                cancel.cancel()
            }
            val start = System.nanoTime()
            val e = thrown<VeldTransportError>("cancelled") { call(CallOptions(cancel = cancel)) }
            check(e.message.orEmpty().endsWith("was cancelled"), "the message: ${e.message}")
            check(System.nanoTime() - start < 2_000_000_000, "cancelling does not wait")
            thrown<VeldTransportError>("cancelled before") { call(CallOptions(cancel = cancel)) }
        }
        val waiting = AtomicInteger()
        val caller = thread {
            try {
                client.readBlocking(ReadRequest("a"))
            } catch (_: VeldTransportError) {
                if (Thread.currentThread().isInterrupted) waiting.incrementAndGet()
            }
        }
        Thread.sleep(100)
        caller.interrupt()
        caller.join(2_000)
        equal(1, waiting.get(), "an interrupted caller stops waiting and stays interrupted")
    }

    private fun limits() {
        val count = AtomicInteger()
        val limited = """{"type":"${TooManyRequests.sig}","title":"TooManyRequests","status":429,"operation":null,"data":{"retryAfter":1}}"""
        Stub { _, socket ->
            if (count.getAndIncrement() % 2 == 0) socket.reply(429, limited, "Retry-After" to "1") else socket.reply(200, ITEM)
        }.use { stub ->
            val patient = ProbeClient(ClientOptions(stub.url, bearer = { "good" }))
            val start = System.nanoTime()
            equal("a", patient.limitedBlocking().id, "waited out")
            check(System.nanoTime() - start >= 1_000_000_000, "the wait the server asked for")
            equal(2, stub.seen.size, "one more request")

            val e = thrown<TooManyRequests>("asked not to wait") {
                ProbeClient(ClientOptions(stub.url, bearer = { "good" }, retryOnLimit = false)).limitedBlocking()
            }
            equal(429 to 1, e.status to e.data.retryAfter, "the typed error")
            count.set(0)
            thrown<TooManyRequests>("a POST that is not idempotent") { patient.limitedPostBlocking(LimitedPostRequest(Change())) }
            count.set(0)
            thrown<TooManyRequests>("a wait longer than the time") { patient.limitedBlocking(CallOptions(timeoutMillis = 500)) }
        }
    }

    /** The work is never done on the thread of the caller, and the caller's executor is used. */
    private fun threads() = Stub { _, socket -> socket.reply(200, ITEM) }.use { stub ->
        val pool = Executors.newSingleThreadExecutor { Thread(it, "app-pool").apply { isDaemon = true } }
        val names = ArrayList<String>()
        val client = ProbeClient(ClientOptions(stub.url, bearer = { names.add(Thread.currentThread().name); "good" }, executor = pool))
        await { client.read(ReadRequest("a")) }
        equal(listOf("app-pool"), names, "the executor of the client")
        pool.shutdown()
        thrown<VeldTransportError>("a closed executor") { await { client.read(ReadRequest("a")) } }
        equal("a", client.readBlocking(ReadRequest("a")).id, "a blocking call does not need it")
    }
}
