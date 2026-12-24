package dev.veld.runtime

import java.io.Closeable
import java.io.IOException
import java.io.InputStreamReader
import java.net.SocketTimeoutException
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.TimeUnit
import java.util.concurrent.locks.ReentrantLock

/** Options of a Server-Sent Events call. */
public class StreamOptions @JvmOverloads constructor(
    /** Resumes after this event: sent as `Last-Event-ID`. */
    public val lastEventId: String? = null,
    /** Reconnects when the connection breaks. Without it a broken connection is a [VeldTransportError]. */
    public val reconnect: Reconnect? = null,
    /** Called with the id of every event that has one. */
    public val onEventId: ((String) -> Unit)? = null,
    /** Headers to add to the request. */
    public val headers: Map<String, String> = emptyMap(),
    /** Ends the stream when it is cancelled. */
    public val cancel: Cancel? = null,
    /** Sees the status and the headers of every answer: one for each connection. */
    public val onResponse: ((ResponseInfo) -> Unit)? = null,
)

/**
 * The items of a Server-Sent Events endpoint. The connection opens when the first item is asked for.
 * Read it with [collect] in a coroutine, or as an iterator on a thread that may wait; one reader at a
 * time. A refused call and a final `error` event raise the typed error. Close it when you are done:
 * that ends a read that waits on another thread.
 */
public class VeldStream<T : Any> internal constructor(
    private val core: ClientCore,
    private val options: ClientOptions,
    private val ep: EndpointSpec<T>,
    private val values: Map<String, Json?>,
    private val stream: StreamOptions,
) : Closeable, Iterator<T> {
    private val cancel = Cancel()
    private val ready = ArrayDeque<SseMessage>()
    private val buffer = CharArray(8192)

    /** Held by the thread that reads, which then is the one to close the connection. */
    private val turn = ReentrantLock()
    private var parser = SseParser()
    private var response: TransportResponse? = null
    private var reader: InputStreamReader? = null
    private var failures = 0

    /** What [hasNext] promised, which [next] gives even when the stream was closed in between. */
    private var promised: SseMessage? = null
    private var unlinkAttempt: (() -> Unit)? = null

    @Volatile
    private var ended = false

    /** The id of the last event, to resume from it later. */
    @Volatile
    public var lastEventId: String? = stream.lastEventId
        private set

    /** After everything that [close] uses: the caller may cancel on another thread while this is made. */
    private val unlink = stream.cancel?.onCancel(::close)

    init {
        if (stream.cancel?.isCancelled == true) cancel.cancel()
    }

    /** Waits for the next item; `false` when the server ended the stream or it was closed. */
    override fun hasNext(): Boolean = reading {
        if (cancel.isCancelled) promised = null
        promised = promised ?: await()
        promised != null
    }

    /** The next event, or `null` at the end of the stream. */
    private fun await(): SseMessage? {
        while (ready.isEmpty() || cancel.isCancelled) {
            if (cancel.isCancelled) finish()
            if (ended) return null
            advance()
        }
        return ready.removeFirst()
    }

    /** Runs [work] as the one reader of the connection, and closes it when it is given up meanwhile. */
    private fun <R> reading(work: () -> R): R {
        turn.lock()
        try {
            return work()
        } catch (e: InterruptedException) {
            finish()
            Thread.currentThread().interrupt()
            throw VeldTransportError("${ep.route} was interrupted", e)
        } finally {
            turn.unlock()
            if (cancel.isCancelled) settle()
        }
    }

    /** Reads until there is an event, or takes one step towards the next connection. */
    private fun advance() {
        try {
            if (!fill()) finish()
        } catch (e: IOException) {
            release()
            if (cancel.isCancelled) return
            retryOr(VeldTransportError(if (e is SocketTimeoutException) e.message.orEmpty() else "${ep.route}: the stream broke", e))
        } catch (e: RuntimeException) {
            finish()
            if (!cancel.isCancelled) throw e
        }
    }

    override fun next(): T = reading { take() ?: throw NoSuchElementException("the stream has ended") }

    /** The next item, or `null` at the end: in one turn, so that a `close()` cannot come in between. */
    private fun take(): T? {
        val message = promised ?: await() ?: return null
        promised = null
        return item(message)
    }

    private fun item(message: SseMessage): T {
        message.id?.let {
            lastEventId = it
            stream.onEventId?.invoke(it)
        }
        val body = try {
            Json.parse(message.data)
        } catch (e: JsonParseException) {
            finish()
            throw VeldTransportError("${ep.route}: an event is not valid JSON", e)
        }
        if (message.event == "error") {
            finish()
            throw core.errorOf(ep, 0, body)
        }
        failures = 0
        val answer = checkNotNull(ep.answer) { "a stream has an item type" }
        return try {
            Wire.decode(answer.schema, body, answer.codec::read) { "${ep.route}: an event does not match the contract" }
        } catch (e: VeldTransportError) {
            finish()
            throw e
        }
    }

    /** Hands every item to [block] until the stream ends. The waiting happens on the client's executor. */
    public suspend fun collect(block: suspend (T) -> Unit) {
        use {
            while (true) block(nextOrNull() ?: return)
        }
    }

    private suspend fun nextOrNull(): T? {
        val pending = Pending<T?>()
        try {
            options.executor.execute { pending.complete(runCatching { reading { take() } }) }
        } catch (e: RejectedExecutionException) {
            pending.complete(Result.failure(VeldTransportError("${ep.route}: the executor refused the call", e)))
        }
        return pending.await()
    }

    /** Closes the connection. A read that waits on another thread ends as if the stream had. */
    override fun close() {
        unlink?.invoke()
        cancel.cancel()
        // On a thread of its own: closing may block, and Android refuses that on the main thread.
        if (!ended) Workers.shared.execute(::settle)
    }

    /** Frees the connection of a stream that was given up, unless a reader is at it: that one does it. */
    private fun settle() {
        if (!turn.tryLock()) return
        try {
            finish()
        } finally {
            turn.unlock()
        }
    }

    /** Reads until there is an event; `false` at the end of the body. */
    private fun fill(): Boolean {
        val from = reader ?: connect()
        while (ready.isEmpty()) {
            val count = from.read(buffer)
            if (count < 0) return false
            ready.addAll(parser.push(String(buffer, 0, count)))
        }
        return true
    }

    /** Opens a connection. Until the answer has begun, it has the time of a call. */
    private fun connect(): InputStreamReader {
        val limit = Deadline(options.timeoutMillis ?: ClientCore.DEFAULT_TIMEOUT)
        val attempt = Cancel()
        val timer = Workers.timer.schedule({ attempt.cancel() }, limit.millis, TimeUnit.MILLISECONDS)
        unlinkAttempt = cancel.onCancel(attempt::cancel)
        try {
            val opened = open(limit, attempt)
            if (attempt.isCancelled) throw SocketTimeoutException()
            return opened
        } catch (e: IOException) {
            if (cancel.isCancelled || (e !is SocketTimeoutException && limit.left() > 0)) throw e
            throw SocketTimeoutException("${ep.route} timed out after ${limit.millis} ms").apply { initCause(e) }
        } finally {
            timer.cancel(false)
        }
    }

    private fun open(limit: Deadline, attempt: Cancel): InputStreamReader {
        val extra = lastEventId?.let { mapOf("last-event-id" to it) }.orEmpty()
        val request = core.request(ep, values, stream.headers, limit.millis, attempt, streaming = true, extra = extra)
        val opened = options.transport.execute(request)
        response = opened
        core.observe(opened, stream.onResponse)
        if (opened.status !in 200..299) {
            val text = opened.body.readBytes().toString(Charsets.UTF_8)
            throw core.errorOf(ep, opened.status, problem(opened.status, text))
        }
        parser = SseParser()
        return InputStreamReader(opened.body, Charsets.UTF_8).also { reader = it }
    }

    private fun problem(status: Int, text: String): Json? = try {
        if (text.isBlank()) null else Json.parse(text)
    } catch (e: JsonParseException) {
        throw VeldTransportError("${ep.route}: response body is not valid JSON (HTTP $status)", e)
    }

    /** Waits before the next attempt, or raises [error] when there is none. */
    private fun retryOr(error: VeldTransportError) {
        val policy = stream.reconnect
        if (policy == null || failures >= policy.retries) {
            finish()
            throw error
        }
        cancel.sleep(policy.delay(failures))
        failures++
    }

    private fun release() {
        val open = response
        response = null
        reader = null
        unlinkAttempt?.invoke()
        try {
            open?.close()
        } catch (_: IOException) {
            // The connection is gone, which is what closing it is for.
        }
    }

    private fun finish() {
        ended = true
        ready.clear()
        release()
        unlink?.invoke()
    }
}

/** One event of a stream. [id] is the last id seen, if any. */
internal data class SseMessage(val event: String, val data: String, val id: String?)

/** Reads a `text/event-stream` body (WHATWG HTML section 9.2) from chunks that end anywhere. */
internal class SseParser {
    private val pending = StringBuilder()
    private val data = ArrayList<String>()
    private var event = ""
    private var id: String? = null
    private var started = false

    /** Takes [chunk] and returns the events it completed. */
    fun push(chunk: String): List<SseMessage> {
        pending.append(chunk)
        if (!started && pending.isNotEmpty()) {
            started = true
            if (pending[0] == '\ufeff') pending.deleteCharAt(0)
        }
        val out = ArrayList<SseMessage>()
        var start = 0
        while (true) {
            var end = start
            while (end < pending.length && pending[end] != '\n' && pending[end] != '\r') end++
            // A CR at the very end may be the first half of CRLF: wait for the next chunk.
            if (end >= pending.length || (pending[end] == '\r' && end + 1 >= pending.length)) break
            line(pending.substring(start, end))?.let(out::add)
            start = end + if (pending[end] == '\r' && pending[end + 1] == '\n') 2 else 1
        }
        pending.delete(0, start)
        return out
    }

    private fun line(line: String): SseMessage? {
        if (line.isEmpty()) {
            val done = if (data.isEmpty()) null else SseMessage(event.ifEmpty { "message" }, data.joinToString("\n"), id)
            data.clear()
            event = ""
            return done
        }
        val field = line.substringBefore(':')
        val value = line.substringAfter(':', "").removePrefix(" ")
        when (field) {
            "data" -> data.add(value)
            "event" -> event = value
            "id" -> if ('\u0000' !in value) id = value
        }
        return null
    }
}
