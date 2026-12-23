package veldtest

import gen.sse.live.LiveClient
import gen.sse.live.NoSuchRoom
import gen.sse.live.QuotaExceeded
import gen.sse.live.RoomEventsRequest
import gen.sse.live.Tick
import gen.sse.live.TicksRequest
import gen.sse.live.VaultClient
import gen.sse.runtime.Cancel
import gen.sse.runtime.ClientOptions
import gen.sse.runtime.Json
import gen.sse.runtime.Reconnect
import gen.sse.runtime.StreamOptions
import gen.sse.runtime.VeldHttpError
import gen.sse.runtime.VeldTransportError
import gen.sse.veld.Unauthorized
import java.io.File
import java.net.URI
import java.time.Instant
import kotlin.concurrent.thread

/** Server-Sent Events against the generated Node server and against the flaky one of `ts/flaky.ts`. */
object Streams {
    private val fast = Reconnect(initialMillis = 30, maxMillis = 100, retries = 3)

    @JvmStatic
    fun main(args: Array<String>) {
        val (server, flaky, wire) = args
        await { items(server) }
        errors(server)
        closing(server)
        auth(server)
        reconnects(flaky)
        parsing(File(wire, "streaming/sse.json"))
        broken()
        println("streams ok")
    }

    private suspend fun items(url: String) {
        val live = LiveClient(ClientOptions(url))
        val seen = ArrayList<Tick>()
        live.ticks(TicksRequest(3)).collect { seen.add(it) }
        val at = Instant.parse("2024-05-01T12:00:00Z")
        equal((0..2).map { Tick(it, "tick $it", at) }, seen, "collected")
        equal(listOf(0, 1, 2), live.ticks(TicksRequest(3)).asSequence().map { it.n }.toList(), "iterated")
        equal(emptyList<Tick>(), live.ticks(TicksRequest(0)).asSequence().toList(), "an empty stream")

        val ids = ArrayList<String>()
        live.roomEvents(RoomEventsRequest("a"), StreamOptions(onEventId = { ids.add(it) })).use { stream ->
            equal(0, stream.next().n, "the first")
            equal("0", stream.lastEventId, "the id of the last event")
            stream.forEach { _ -> }
        }
        equal(listOf("0", "1", "2"), ids, "the ids")
        val later = live.roomEvents(RoomEventsRequest("a"), StreamOptions(lastEventId = "4"))
        equal(listOf(5, 6, 7), later.asSequence().map { it.n }.toList(), "resumed by hand")
    }

    private fun errors(url: String) {
        val live = LiveClient(ClientOptions(url))
        val refused = thrown<QuotaExceeded>("before the first event") { live.ticks(TicksRequest(-1)).next() }
        equal(429 to 0, refused.status to refused.data.limit, "a refused stream")
        val seen = ArrayList<Int>()
        val late = thrown<QuotaExceeded>("after two events") {
            for (tick in live.ticks(TicksRequest(5, failAt = 2))) seen.add(tick.n)
        }
        equal(listOf(0, 1) to 2, seen to late.data.limit, "a final error event")
        check(late.op.orEmpty().contains("Live.ticks@"), "op ${late.op}")
        thrown<NoSuchRoom>("no such room") { live.roomEvents(RoomEventsRequest("nope")).hasNext() }
        equal("nope", thrown<NoSuchRoom>("collected") {
            await { live.roomEvents(RoomEventsRequest("nope")).collect {} }
        }.data.room, "data")
        val bad = live.roomEvents(RoomEventsRequest("bad2"))
        equal(0, bad.next().n, "an item before the bad one")
        thrown<VeldTransportError>("an item that breaks the contract") { bad.next() }
        check(!bad.hasNext(), "a failed stream has ended")
    }

    private fun closing(url: String) {
        val live = LiveClient(ClientOptions(url))
        // Closed while a read waits on another thread.
        val stream = live.forever()
        equal(0, stream.next().n, "the first")
        val reader = thread { stream.forEach { _ -> } }
        Thread.sleep(50)
        stream.close()
        reader.join(2_000)
        check(!reader.isAlive, "closing ends the read")
        check(!stream.hasNext(), "closed")
        stream.close()

        val cancel = Cancel()
        var count = 0
        await { live.forever(StreamOptions(cancel = cancel)).collect { if (++count == 3) cancel.cancel() } }
        check(count in 3..20, "cancelled after three: $count")
        val before = live.forever(StreamOptions(cancel = cancel))
        check(!before.hasNext(), "cancelled before it opened")
    }

    /** A stream with nothing to say must close at once too: no byte comes to wake the reader. */
    private fun idle() = Stub { _, socket ->
        socket.getOutputStream().write("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n: hello\n\n".toByteArray())
        socket.getOutputStream().flush()
        Thread.sleep(5_000)
    }.use { stub ->
        val stream = LiveClient(ClientOptions(stub.url, timeoutMillis = 300)).forever()
        val reader = thread { stream.forEach { _ -> } }
        Thread.sleep(700)
        check(reader.isAlive, "the time to connect does not end an idle stream")
        val start = System.nanoTime()
        stream.close()
        reader.join(2_000)
        check(!reader.isAlive && System.nanoTime() - start < 1_000_000_000, "an idle stream closes at once")
    }

    /** A server that takes the request and never answers: the time to connect ends it. */
    private fun silent() = Stub { _, _ -> Thread.sleep(5_000) }.use { stub ->
        val outcome = java.util.concurrent.ArrayBlockingQueue<Result<Boolean>>(1)
        val stream = LiveClient(ClientOptions(stub.url, timeoutMillis = 300)).forever()
        thread(isDaemon = true) { outcome.add(runCatching { stream.hasNext() }) }
        val e = outcome.poll(2, java.util.concurrent.TimeUnit.SECONDS)?.exceptionOrNull()
        check(e is VeldTransportError && "timed out" in e.message.orEmpty(), "no answer: $e")
    }

    private fun auth(url: String) {
        equal(2, VaultClient(ClientOptions(url, bearer = { "good" })).feed().asSequence().count(), "with a token")
        thrown<Unauthorized>("without a token") { VaultClient(ClientOptions(url)).feed().next() }
    }

    private fun connections(url: String, key: String): List<Json.Obj> {
        val text = URI("$url/__seen?key=$key").toURL().readText()
        return (Json.parse(text) as Json.Arr).items.map { it as Json.Obj }
    }

    private fun reconnects(url: String) {
        val live = LiveClient(ClientOptions(url))
        val prefix = LiveClient::class.java.name.substringBefore(".live")
        val room = { name: String -> "$name-$prefix" }
        val got = ArrayList<Int>()
        thrown<VeldTransportError>("off by default") {
            for (tick in live.roomEvents(RoomEventsRequest(room("resume-off")))) got.add(tick.n)
        }
        equal(listOf(0, 1), got, "what came before the break")
        equal(1, connections(url, room("resume-off")).size, "no second connection")

        val resumed = live.roomEvents(RoomEventsRequest(room("resume-on")), StreamOptions(reconnect = fast))
        equal(listOf(0, 1, 2, 3), resumed.asSequence().map { it.n }.toList(), "one continuous stream")
        val seen = connections(url, room("resume-on"))
        equal(listOf(null, Json.of("1")), seen.map { it["lastEventId"] }, "resumed after the last event")

        thrown<VeldTransportError>("attempts used up") {
            live.roomEvents(RoomEventsRequest(room("always")), StreamOptions(reconnect = fast)).hasNext()
        }
        val always = connections(url, room("always")).map { (it["at"] as Json.Num).value }
        equal(4, always.size, "the first and three more")
        check(always.last() - always.first() >= 30 + 60 + 100 - 15, "waits 30, 60 and 100 ms: $always")

        thrown<NoSuchRoom>("a typed error") {
            live.roomEvents(RoomEventsRequest(room("missing")), StreamOptions(reconnect = fast)).hasNext()
        }
        equal(1, connections(url, room("missing")).size, "a typed error is an answer")
    }

    /** The parser of the runtime, through a server that sends the chunks of the golden. */
    private fun parsing(file: File) {
        val cases = ((Json.parse(file.readText()) as Json.Obj)["parse"] as Json.Arr).items.map { it as Json.Obj }
        for (case in cases) {
            val name = (case["name"] as Json.Str).value
            val chunks = (case["chunks"] as Json.Arr).items.map { (it as Json.Str).value }
            Stub { _, socket ->
                val out = socket.getOutputStream()
                out.write("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n".toByteArray())
                for (chunk in chunks) {
                    out.write(chunk.toByteArray())
                    out.flush()
                    Thread.sleep(5)
                }
            }.use { stub ->
                val expected = (case["events"] as Json.Arr).items.map { it as Json.Obj }
                val ids = ArrayList<String>()
                val stream = LiveClient(ClientOptions(stub.url)).forever(StreamOptions(onEventId = { ids.add(it) }))
                // An event reaches the decoder, which says what is wrong with it; no event is a clean end.
                if (expected.isEmpty()) {
                    check(!stream.hasNext(), "$name: no event")
                } else {
                    check(stream.hasNext(), "$name: an event")
                    val first = expected.first()
                    val id = (first["id"] as? Json.Str)?.value
                    val event = (first["event"] as Json.Str).value
                    val e = thrown<RuntimeException>(name) { stream.next() }
                    if (event == "error") check(e is VeldHttpError, "$name: $e") else check(e is VeldTransportError, "$name: $e")
                    equal(listOfNotNull(id), ids, "$name: the id")
                }
            }
        }
        println("sse: ${cases.size} cases")
    }

    private fun broken() {
        idle()
        silent()
        Stub { _, socket -> socket.reply(200, "data: {\"n\":1,\"label\":\"a\",\"when\":\"2024-05-01T12:00:00Z\"}\n\ndata: {") }.use { stub ->
            val stream = LiveClient(ClientOptions(stub.url)).forever()
            equal(1, stream.next().n, "a whole event")
            check(!stream.hasNext(), "half an event is dropped")
        }
    }
}
