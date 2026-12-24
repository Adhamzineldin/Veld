package dev.veld.runtime

import java.io.Closeable
import java.net.SocketTimeoutException
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.TimeUnit

/** Opens WebSockets. [OkHttpTransport] is one. */
public interface WebSocketTransport {
    /** Starts to connect to [url] and tells [listener] how it goes, from any thread. */
    public fun connect(url: String, listener: SocketListener): SocketConnection
}

/** A socket that is open or opening. */
public interface SocketConnection {
    /** Sends a text frame; `false` when the socket cannot take it any more. */
    public fun send(text: String): Boolean

    /** Closes the socket, or gives it up when it is still opening, and returns at once. */
    public fun close(code: Int, reason: String)
}

/** What happens on a socket. After [onClosed] or [onFailure] nothing follows. */
public interface SocketListener {
    public fun onOpen()

    public fun onText(text: String)

    public fun onClosed(code: Int)

    public fun onFailure(error: Throwable)
}

/** Options of a WebSocket call. */
public class ChannelOptions @JvmOverloads constructor(
    /**
     * Reconnects when the connection breaks; what is sent meanwhile waits for the next connection.
     * Without it a broken connection is a [VeldTransportError].
     */
    public val reconnect: Reconnect? = null,
    /** Closes the channel when it is cancelled. */
    public val cancel: Cancel? = null,
)

/**
 * A WebSocket endpoint: [send] messages, and read the answers with [collect] in a coroutine or as an
 * iterator on a thread that may wait. A final error frame raises the typed error. Close it when you
 * are done. Whatever ends the channel closes its socket.
 */
public class VeldChannel<I : Any, O : Any> internal constructor(
    private val core: ClientCore,
    private val options: ClientOptions,
    private val ep: EndpointSpec<O>,
    private val message: Body<I>?,
    private val values: Map<String, Json?>,
    private val channel: ChannelOptions,
) : Closeable, Iterator<O> {
    private val arrived = LinkedBlockingQueue<Arrival<O>>()
    private val outbox = ArrayDeque<String>()
    private var next: Arrival<O>? = null
    private var socket: Socket? = null
    private var failures = 0
    private var closed = false

    /** After everything that [close] uses: the caller may cancel on another thread while this is made. */
    private val unlink = channel.cancel?.onCancel(::close)

    private sealed class Arrival<out T> {
        class Item<T>(val value: T) : Arrival<T>()

        class Failed(val error: Throwable) : Arrival<Nothing>()

        object End : Arrival<Nothing>()
    }

    internal fun open(): VeldChannel<I, O> {
        if (channel.cancel?.isCancelled == true) return apply { close() }
        try {
            options.executor.execute(::connect)
        } catch (e: RejectedExecutionException) {
            end(Arrival.Failed(VeldTransportError("${ep.route}: the executor refused the call", e)))
        }
        return this
    }

    /**
     * Sends one message, or keeps it until the socket is open. Throws the contract's
     * `ValidationError` for a message that breaks it.
     */
    public fun send(message: I) {
        val body = this.message ?: throw VeldTransportError("${ep.route}: this endpoint takes no messages")
        val json = body.codec.write(message)
        core.checkMessage(ep, body.schema, json)
        val text = Wire.prepare(body.schema, json, request = true).canonical()
        synchronized(this) {
            if (closed) throw VeldTransportError("${ep.route}: the WebSocket is closed")
            // Behind what still waits, so that messages arrive in the order they were sent.
            outbox.add(text)
            socket?.flush()
        }
    }

    /** Waits for the next answer; `false` when the channel has ended. */
    override fun hasNext(): Boolean {
        val head: Arrival<O> = next ?: try {
            arrived.take()
        } catch (e: InterruptedException) {
            Thread.currentThread().interrupt()
            throw VeldTransportError("${ep.route} was interrupted", e)
        }
        next = head
        return when (head) {
            is Arrival.Item -> true
            is Arrival.End -> false
            is Arrival.Failed -> {
                next = Arrival.End
                throw head.error
            }
        }
    }

    override fun next(): O {
        if (!hasNext()) throw NoSuchElementException("the channel has ended")
        val item = next as Arrival.Item<O>
        next = null
        return item.value
    }

    /** Hands every answer to [block] until the channel ends. The waiting happens on the client's executor. */
    public suspend fun collect(block: suspend (O) -> Unit) {
        use {
            while (true) block(nextOrNull() ?: return)
        }
    }

    private suspend fun nextOrNull(): O? {
        val pending = Pending<O?>()
        try {
            options.executor.execute { pending.complete(runCatching { if (hasNext()) next() else null }) }
        } catch (e: RejectedExecutionException) {
            pending.complete(Result.failure(VeldTransportError("${ep.route}: the executor refused the call", e)))
        }
        return pending.await()
    }

    /** Closes the socket. A read that waits on another thread ends. */
    override fun close(): Unit = end(Arrival.End)

    /** Ends the channel once, and closes the socket it has. Later calls do nothing. */
    private fun end(last: Arrival<O>) {
        val open = synchronized(this) {
            if (closed) return
            closed = true
            outbox.clear()
            socket.also { socket = null }
        }
        arrived.add(last)
        unlink?.invoke()
        open?.connection?.close(NORMAL, "client closed")
    }

    private fun connect() {
        val opening = Socket()
        synchronized(this) {
            if (closed) return
            socket = opening
        }
        opening.limit()
        try {
            val transport = options.transport as? WebSocketTransport
                ?: throw VeldTransportError("${ep.route}: the transport of this client has no WebSocket")
            val url = core.webSocketUrl(ep, values)
            synchronized(this) {
                // Making the URL asks the caller for a token, which may take longer than there is time.
                if (socket !== opening) return
                opening.start(transport.connect(url, opening))
            }
        } catch (e: RuntimeException) {
            if (synchronized(this) { socket === opening }) end(Arrival.Failed(e))
        } catch (e: Exception) {
            // The caller's `bearer` or `apiKey` could not answer: the same as no connection.
            opening.onFailure(e)
        }
    }

    /** One connection of the channel. A connection that was replaced is not heard any more. */
    private inner class Socket : SocketListener {
        var connection: SocketConnection? = null

        @Volatile
        private var openedAt: Long? = null

        /** Takes the [connection] of the transport, which may have opened, or failed, already. */
        fun start(connection: SocketConnection) {
            this.connection = connection
            if (closed) return connection.close(NORMAL, "client closed")
            flush()
        }

        /** Starts the time there is to open. */
        fun limit() {
            Workers.timer.schedule(::expire, options.timeoutMillis ?: ClientCore.DEFAULT_TIMEOUT, TimeUnit.MILLISECONDS)
        }

        /** Sends what waits. What the socket does not take stays for the next connection. */
        fun flush() {
            if (openedAt == null) return
            while (outbox.isNotEmpty() && connection?.send(outbox.first()) == true) outbox.removeFirst()
        }

        /** Gives up a connection that is still not open. */
        private fun expire() {
            if (openedAt != null || synchronized(this@VeldChannel) { socket !== this }) return
            connection?.close(NORMAL, "not opened in time")
            onFailure(SocketTimeoutException("not open in time"))
        }

        override fun onOpen(): Unit = synchronized(this@VeldChannel) {
            openedAt = System.nanoTime()
            flush()
        }

        override fun onText(text: String) {
            failures = 0
            try {
                val frame = Json.parse(text) as? Json.Obj
                val data = frame?.get("data")
                val answer = ep.answer
                when {
                    frame?.get("error") != null -> end(Arrival.Failed(core.errorOf(ep, 0, frame["error"])))
                    data != null && answer != null -> arrived.add(Arrival.Item(read(answer, data)))
                    else -> throw VeldTransportError("${ep.route}: unrecognised frame")
                }
            } catch (e: JsonParseException) {
                end(Arrival.Failed(VeldTransportError("${ep.route}: a frame is not valid JSON", e)))
            } catch (e: VeldTransportError) {
                end(Arrival.Failed(e))
            }
        }

        private fun read(answer: Body<O>, data: Json): O =
            Wire.decode(answer.schema, data, answer.codec::read) { "${ep.route}: a frame does not match the contract" }

        override fun onClosed(code: Int) {
            val isEnd = code == NORMAL || code == NO_STATUS
            lost(if (isEnd) null else VeldTransportError("${ep.route}: the WebSocket closed (code $code)"))
        }

        override fun onFailure(error: Throwable) {
            val what = if (openedAt == null) "could not connect" else "the WebSocket broke"
            lost(VeldTransportError("${ep.route}: $what", error))
        }

        /** Tries again after an [error] when that is wanted. A connection that lived long was a healthy one. */
        private fun lost(error: VeldTransportError?) {
            val policy = channel.reconnect
            val delay = synchronized(this@VeldChannel) {
                if (closed || socket !== this) return
                socket = null
                val since = openedAt
                if (policy != null && since != null && System.nanoTime() - since >= policy.maxMillis * 1_000_000) failures = 0
                if (error == null || policy == null || failures >= policy.retries) null else policy.delay(failures++)
            }
            when {
                error == null -> end(Arrival.End)
                delay == null -> end(Arrival.Failed(error))
                else -> Workers.timer.schedule({ open() }, delay, TimeUnit.MILLISECONDS)
            }
        }
    }

    private companion object {
        const val NORMAL = 1000
        const val NO_STATUS = 1005
    }
}
