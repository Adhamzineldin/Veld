package dev.veld.runtime

import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executor
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.ThreadFactory
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import kotlin.coroutines.resumeWithException
import kotlin.coroutines.suspendCoroutine

/** A user name and a password, for `@auth(basic)`. */
public class Credentials(
    public val username: String,
    public val password: String,
) {
    /** The user name only. */
    override fun toString(): String = "Credentials($username)"
}

/** What the client reports when a server runs other rules than it was generated from. */
public data class ContractMismatch(
    public val service: String,
    public val clientDigest: String,
    public val serverDigest: String,
)

/**
 * How a client reaches its service. Only [baseUrl] is required, and nothing is read from the
 * environment. The functions are called for every request, on the thread that sends it.
 */
public class ClientOptions @JvmOverloads constructor(
    /** The address of the service, for example `https://api.example.com`. */
    public val baseUrl: String,
    /** The token of `@auth(bearer)`. */
    public val bearer: (() -> String)? = null,
    /** The credentials of `@auth(basic)`. */
    public val basic: (() -> Credentials)? = null,
    /** The key of `@auth(apiKey)`. */
    public val apiKey: (() -> String)? = null,
    /** Headers to add to every request. */
    public val headers: (() -> Map<String, String>)? = null,
    /**
     * The time a whole call may take, and a stream or a WebSocket to open. Without it an endpoint's own
     * `@timeout` counts for its calls, else 30 seconds.
     */
    public val timeoutMillis: Long? = null,
    /** Whether requests are checked before they are sent. */
    public val validate: Boolean = VELD_VALIDATE,
    /** Whether that check includes the rules of the contract. */
    public val checkRules: Boolean = true,
    /** Whether a `429` that says when to come back is waited out once, for a call that may be repeated. */
    public val retryOnLimit: Boolean = true,
    /** What sends the requests. */
    // #if no_okhttp
    public val transport: Transport = UrlConnectionTransport(),
    // #endif
    // #if okhttp
    public val transport: Transport = OkHttpTransport(),
    // #endif
    /** Where the `suspend` functions do their work; never the caller's thread. */
    public val executor: Executor = Workers.shared,
    /** Called once for each set of rules a server announces that is not this client's. */
    public val onContractMismatch: ((ContractMismatch) -> Unit)? = null,
)

/** Options of one call. */
public class CallOptions @JvmOverloads constructor(
    /** The time the whole call may take, answer included. */
    public val timeoutMillis: Long? = null,
    /** Headers to add to this request. */
    public val headers: Map<String, String> = emptyMap(),
    /** Lets another thread give the call up. */
    public val cancel: Cancel? = null,
    /** Sees the status and the headers of the answer, for example its `ETag`. */
    public val onResponse: ((ResponseInfo) -> Unit)? = null,
)

/** The status and the headers of an answer; header names are in lower case. */
public class ResponseInfo internal constructor(
    public val status: Int,
    public val headers: Map<String, String>,
) {
    /** The `ETag` of the answer as it was sent, quotes included. */
    public val etag: String? get() = headers["etag"]
}

/** Gives up the calls it was passed to: they fail with a [VeldTransportError], streams just end. */
public class Cancel {
    private val done = AtomicBoolean()
    private val latch = CountDownLatch(1)
    private val actions = CopyOnWriteArrayList<() -> Unit>()

    /** Whether [cancel] was called. */
    public val isCancelled: Boolean get() = done.get()

    /** Closes the connections of the calls. Returns at once and may be called from any thread. */
    public fun cancel() {
        if (!done.compareAndSet(false, true)) return
        latch.countDown()
        for (action in actions) run(action)
    }

    /** Runs [action] when this is cancelled, on a thread of its own: closing a connection may block. */
    internal fun onCancel(action: () -> Unit): () -> Unit {
        actions.add(action)
        if (isCancelled) run(action)
        return { actions.remove(action) }
    }

    private fun run(action: () -> Unit) {
        if (actions.remove(action)) Workers.shared.execute(action)
    }

    /** Waits; `false` when it was cancelled first. */
    internal fun sleep(millis: Long): Boolean = !latch.await(millis, TimeUnit.MILLISECONDS)
}

/** The threads of the runtime. They are daemons, so they never keep a program alive. */
internal object Workers {
    val shared: ExecutorService by lazy { Executors.newCachedThreadPool(named("veld-call")) }

    val timer: ScheduledExecutorService by lazy { Executors.newSingleThreadScheduledExecutor(named("veld-timer")) }

    private fun named(name: String): ThreadFactory {
        val count = AtomicInteger()
        return ThreadFactory { task -> Thread(task, "$name-${count.incrementAndGet()}").apply { isDaemon = true } }
    }
}

/** The result of work that another thread does; the first outcome counts. */
internal class Pending<T> {
    private val latch = CountDownLatch(1)
    private var result: Result<T>? = null
    private var listener: ((Result<T>) -> Unit)? = null

    fun complete(outcome: Result<T>) {
        val heard = synchronized(this) {
            if (result != null) return
            result = outcome
            listener
        }
        latch.countDown()
        heard?.invoke(outcome)
    }

    private fun onComplete(action: (Result<T>) -> Unit) {
        val known = synchronized(this) {
            if (result == null) listener = action
            result
        }
        known?.let(action)
    }

    suspend fun await(): T = suspendCoroutine { waiting ->
        onComplete { outcome -> outcome.fold({ waiting.resumeWith(Result.success(it)) }, waiting::resumeWithException) }
    }

    fun awaitBlocking(): T {
        latch.await()
        return synchronized(this) { checkNotNull(result) }.getOrThrow()
    }
}
