package veldtest

import gen.ws.live.ChatRequest
import gen.ws.live.Heard
import gen.ws.live.LiveClient
import gen.ws.live.NoSuchRoom
import gen.ws.live.Say
import gen.ws.live.VaultClient
import gen.ws.runtime.Cancel
import gen.ws.runtime.ChannelOptions
import gen.ws.runtime.ClientOptions
import gen.ws.runtime.Json
import gen.ws.runtime.Reconnect
import gen.ws.runtime.UrlConnectionTransport
import gen.ws.runtime.VeldTransportError
import gen.ws.veld.ValidationError
import java.net.URI
import kotlin.concurrent.thread

/** WebSockets over OkHttp, against the generated Node server and the flaky one of `ts/flaky.ts`. */
object Sockets {
    private val fast = ChannelOptions(Reconnect(initialMillis = 30, maxMillis = 100, retries = 3))

    @JvmStatic
    fun main(args: Array<String>) {
        val (server, flaky) = args
        talk(server)
        await { shapes(server) }
        errors(server)
        closing(server)
        reconnects(flaky)
        println("sockets ok")
    }

    private fun talk(url: String) {
        LiveClient(ClientOptions(url)).chat(ChatRequest("a b", nick = "ada & co")).use { chat ->
            chat.send(Say("hello"))
            chat.send(Say("loud", loud = true))
            equal(Heard("ada & co", "hello", 0), chat.next(), "the first answer")
            equal(Heard("ada & co", "LOUD", 1), chat.next(), "the second answer")
            val e = thrown<ValidationError>("a message that breaks the contract") { chat.send(Say("")) }
            equal(listOf("message.text"), e.data.issues.map { it.path }, "where")
            chat.send(Say("still open"))
            equal("still open", chat.next().text, "a refused message closes nothing")
        }
    }

    private suspend fun shapes(url: String) {
        val live = LiveClient(ClientOptions(url))
        val seen = ArrayList<Int>()
        live.announce().collect { seen.add(it.n) }
        equal(listOf(0, 1, 2), seen, "the server only talks")
        val sink = live.sink()
        sink.send(Say("one"))
        sink.send(Say("two"))
        check(!sink.hasNext(), "the client only talks; the server ends it")
        val vault = VaultClient(ClientOptions(url, bearer = { "good" })).echo()
        vault.send(Say("secret"))
        equal("secret", vault.next().text, "the token travels")
        vault.close()
    }

    private fun errors(url: String) {
        val live = LiveClient(ClientOptions(url))
        val locked = live.chat(ChatRequest("locked"))
        val e = thrown<NoSuchRoom>("a final error frame") { locked.next() }
        equal("locked", e.data.room, "data")
        check(e.op.orEmpty().contains("Live.chat@"), "op ${e.op}")
        check(!locked.hasNext(), "it has ended")
        thrown<RuntimeException>("without a token") { VaultClient(ClientOptions(url)).echo().next() }
        val nowhere = LiveClient(ClientOptions("http://127.0.0.1:1")).chat(ChatRequest("a"))
        thrown<VeldTransportError>("nobody there") { nowhere.next() }
        val plain = LiveClient(ClientOptions(url, transport = UrlConnectionTransport())).announce()
        thrown<VeldTransportError>("a transport without WebSocket") { plain.next() }
    }

    private fun closing(url: String) {
        val live = LiveClient(ClientOptions(url))
        val chat = live.chat(ChatRequest("a"))
        chat.send(Say("x"))
        equal("x", chat.next().text, "an answer")
        val reader = thread { check(!chat.hasNext(), "closed") }
        Thread.sleep(50)
        chat.close()
        reader.join(2_000)
        check(!reader.isAlive, "closing ends the read")
        thrown<VeldTransportError>("closed") { chat.send(Say("y")) }
        val cancel = Cancel()
        val other = live.chat(ChatRequest("a"), ChannelOptions(cancel = cancel))
        cancel.cancel()
        check(!other.hasNext(), "cancelled")
    }

    private fun connections(url: String, room: String): Int =
        (Json.parse(URI("$url/__seen?key=ws:$room").toURL().readText()) as Json.Arr).items.size

    private fun reconnects(url: String) {
        val live = LiveClient(ClientOptions(url))
        val seen = ArrayList<Int>()
        thrown<VeldTransportError>("off by default") {
            for (heard in live.chat(ChatRequest("resume-off"))) seen.add(heard.seq)
        }
        equal(listOf(0) to 1, seen to connections(url, "resume-off"), "one connection")
        val resumed = live.chat(ChatRequest("resume-on"), fast).asSequence().map { it.seq }.toList()
        equal(listOf(0, 1, 2) to 2, resumed to connections(url, "resume-on"), "one continuous channel")

        val slow = ChannelOptions(Reconnect(initialMillis = 300, maxMillis = 300, retries = 3))
        live.chat(ChatRequest("queue-a"), slow).use { chat ->
            eventually("connected") { connections(url, "queue-a") == 1 }
            Thread.sleep(80)
            chat.send(Say("later"))
            equal("later", chat.next().text, "what was sent meanwhile arrives")
        }
        equal(2, connections(url, "queue-a"), "reconnected once")

        // The longest wait is also how long a healthy connection lives, so it is far above a drop.
        val two = ChannelOptions(Reconnect(initialMillis = 20, maxMillis = 5_000, retries = 2))
        thrown<VeldTransportError>("attempts used up") { live.chat(ChatRequest("always-a"), two).next() }
        equal(3, connections(url, "always-a"), "the first and two more")
        thrown<NoSuchRoom>("a typed error") { live.chat(ChatRequest("nosuch-a"), fast).next() }
        equal(1, connections(url, "nosuch-a"), "a typed error is an answer")

        val waiting = live.chat(ChatRequest("always-b"), ChannelOptions(Reconnect(250, 250, 9)))
        eventually("connected") { connections(url, "always-b") == 1 }
        waiting.close()
        Thread.sleep(500)
        equal(1, connections(url, "always-b"), "a closed channel does not come back")
    }
}
