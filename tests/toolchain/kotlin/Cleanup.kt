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
import gen.ws.runtime.Reconnect
import gen.ws.runtime.SocketConnection
import gen.ws.runtime.SocketListener
import gen.ws.runtime.StreamOptions
import gen.ws.runtime.Transport
import gen.ws.runtime.TransportRequest
import gen.ws.runtime.TransportResponse
import gen.ws.runtime.VeldTransportError
import gen.ws.runtime.WebSocketTransport
import java.io.IOException
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlin.concurrent.thread

/** Every connection is given back, however a stream or a channel ends. The transport is a fake that counts. */
object Cleanup {
    private const val TICK = "data: {\"n\":1,\"label\":\"a\",\"when\":\"2024-05-01T12:00:00Z\"}\n\n"
    private const val HEARD = """{"data":{"from":"a","text":"b","seq":1}}"""

    private class Streaming(private val body: String, private val status: Int = 200) : Transport {
        val opened = AtomicInteger()
        val closed = AtomicInteger()

        override fun execute(request: TransportRequest): TransportResponse {
            opened.incrementAndGet()
            return TransportResponse(status, emptyMap(), body.byteInputStream()) { closed.incrementAndGet() }
        }

        fun client() = LiveClient(ClientOptions("http://x", transport = this))

        fun given(what: String) = eventually("$what closes the connection") { opened.get() > 0 && closed.get() == opened.get() }
    }

    /** A socket the test plays by hand. [atOnce] opens it before `connect` returns. */
    private class Sockets(private val atOnce: Boolean = false) : Transport, WebSocketTransport, SocketConnection {
        val sent = CopyOnWriteArrayList<String>()
        val closes = AtomicInteger()
        @Volatile var listener: SocketListener? = null

        override fun execute(request: TransportRequest): TransportResponse = throw IOException("no HTTP here")

        override fun connect(url: String, listener: SocketListener): SocketConnection {
            if (atOnce) listener.onOpen()
            this.listener = listener
            return this
        }

        override fun send(text: String): Boolean = sent.add(text)

        override fun close(code: Int, reason: String) {
            closes.incrementAndGet()
        }

        fun opened(): SocketListener {
            eventually("connecting") { listener != null }
            return checkNotNull(listener).also { if (!atOnce) it.onOpen() }
        }

        fun client() = LiveClient(ClientOptions("http://x", transport = this))
    }

    @JvmStatic
    fun main(args: Array<String>) {
        all(
            "a stream closed between two items" to {
                val fake = Streaming(TICK + TICK)
                val stream = fake.client().forever()
                equal(1, stream.next().n, "an item")
                stream.close()
                fake.given("close()")
                check(!stream.hasNext(), "it has ended")
            },
            "a stream cancelled between two items" to {
                val fake = Streaming(TICK + TICK)
                val cancel = Cancel()
                val stream = fake.client().forever(StreamOptions(cancel = cancel))
                equal(1, stream.next().n, "an item")
                cancel.cancel()
                fake.given("cancel()")
            },
            "a stream read to its end" to {
                val fake = Streaming(TICK)
                equal(1, fake.client().forever().asSequence().count(), "items")
                fake.given("the end")
            },
            "a loop that is left" to {
                val fake = Streaming(TICK + TICK)
                thrown<IllegalStateException>("left") { await { fake.client().forever().collect { error("enough") } } }
                fake.given("leaving collect")
            },
            "a refused stream" to {
                val fake = Streaming("{}", 500)
                thrown<RuntimeException>("refused") { fake.client().forever().next() }
                fake.given("a refusal")
            },
            "an interrupted wait" to ::interrupted,
            "a token that cannot be had" to {
                val client = VaultClient(ClientOptions("http://x", bearer = { throw IOException("offline") }, transport = Sockets()))
                val outcome = CopyOnWriteArrayList<Throwable>()
                val reader = thread(isDaemon = true) { runCatching { client.echo().next() }.exceptionOrNull()?.let(outcome::add) }
                reader.join(2_000)
                check(outcome.singleOrNull() is VeldTransportError, "the reader hears of it: $outcome")
            },
            "a socket that is open at once" to {
                val fake = Sockets(atOnce = true)
                val chat = fake.client().chat(ChatRequest("a"))
                chat.send(Say("one"))
                eventually("the message") { fake.sent.size == 1 }
                chat.close()
                eventually("a close") { fake.closes.get() == 1 }
            },
            "the messages keep their order" to ::ordered,
            "a typed error frame" to {
                val fake = Sockets()
                val chat = fake.client().chat(ChatRequest("a"))
                val problem = """{"type":"${NoSuchRoom.sig}","title":"NoSuchRoom","status":404,"operation":null,"data":{"room":"a"}}"""
                fake.opened().onText("""{"error":$problem}""")
                thrown<NoSuchRoom>("the error") { chat.next() }
                eventually("the error closes the socket") { fake.closes.get() == 1 }
                thrown<VeldTransportError>("nothing is sent after it") { chat.send(Say("x")) }
            },
            "a frame that is not JSON" to {
                val fake = Sockets()
                val chat = fake.client().chat(ChatRequest("a"))
                fake.opened().onText("{")
                thrown<VeldTransportError>("the error") { chat.next() }
                eventually("it closes the socket") { fake.closes.get() == 1 }
            },
            "a socket that never opens" to {
                val fake = Sockets()
                val client = LiveClient(ClientOptions("http://x", timeoutMillis = 200, transport = fake))
                val e = thrown<VeldTransportError>("the time to open") { client.chat(ChatRequest("a")).next() }
                check("could not connect" in e.message.orEmpty(), "message: ${e.message}")
                equal(1, fake.closes.get(), "it is given up")
            },
            "answers after a close are dropped" to {
                val fake = Sockets()
                val chat = fake.client().chat(ChatRequest("a"))
                val socket = fake.opened()
                socket.onText(HEARD)
                equal(Heard("a", "b", 1), chat.next(), "an answer")
                chat.close()
                socket.onText(HEARD)
                check(!chat.hasNext(), "it has ended")
                equal(1, fake.closes.get(), "closed once")
            },
        )
        println("cleanup ok")
    }

    /** A thread that waits for the next attempt is interrupted: an error of the runtime, as in a call. */
    private fun interrupted() {
        val broken = object : Transport {
            override fun execute(request: TransportRequest): TransportResponse = throw IOException("down")
        }
        val stream = LiveClient(ClientOptions("http://x", transport = broken))
            .forever(StreamOptions(reconnect = Reconnect(initialMillis = 10_000)))
        val outcome = CopyOnWriteArrayList<Any?>()
        val reader = thread {
            outcome.add(runCatching { stream.hasNext() }.exceptionOrNull())
            outcome.add(Thread.currentThread().isInterrupted)
        }
        Thread.sleep(100)
        reader.interrupt()
        reader.join(2_000)
        check(outcome.firstOrNull() is VeldTransportError, "the error: ${outcome.firstOrNull()}")
        equal<Any?>(true, outcome.last(), "the thread stays interrupted")
        check(!stream.hasNext(), "it has ended")
    }

    /** Messages sent before, while and after the socket opens arrive in the order they were sent. */
    private fun ordered() {
        repeat(50) {
            val fake = Sockets()
            val chat = fake.client().chat(ChatRequest("a"))
            eventually("connecting") { fake.listener != null }
            val opener = thread { fake.listener?.onOpen() }
            for (n in 0 until 40) chat.send(Say("m$n"))
            opener.join()
            eventually("all messages") { fake.sent.size == 40 }
            val order = fake.sent.map { it.substringAfter("\"m").substringBefore('"').toInt() }
            equal((0 until 40).toList(), order, "the order")
            chat.close()
        }
    }
}
