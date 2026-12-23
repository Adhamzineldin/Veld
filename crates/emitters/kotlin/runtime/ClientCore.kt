package dev.veld.runtime

import java.io.IOException
import java.net.SocketTimeoutException
import java.util.concurrent.Executor
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.TimeUnit
// #if rules
import java.util.concurrent.ConcurrentHashMap
// #endif

/** Where a parameter travels. */
internal enum class Binding { PATH, QUERY, QUERY_OBJECT, HEADER, BODY }

/** A parameter of an endpoint. [name] is its name in the contract, [key] the header it travels in. */
internal class ParamSpec(
    val name: String,
    val binding: Binding,
    val schema: Schema,
    val optional: Boolean = false,
    val key: String = name,
) {
    /** The start of the path of an issue. */
    val location: String = when (binding) {
        Binding.PATH -> "path.$name"
        Binding.QUERY -> "query.$name"
        Binding.QUERY_OBJECT -> "query"
        Binding.HEADER -> "header.$key"
        Binding.BODY -> "body"
    }
}

/** How a request says who sends it. */
internal sealed class Auth {
    object Bearer : Auth()

    object Basic : Auth()

    class ApiKey(val header: String = "X-API-Key") : Auth()
}

/** A JSON body: its schema and its codec. */
internal class Body<T : Any>(val schema: Schema, val codec: VeldCodec<T>)

/** What the client knows of an endpoint. An endpoint without an [answer] returns [Unit]. */
internal class EndpointSpec<T : Any>(
    /** The signature of the operation. */
    val sig: String,
    val method: String,
    val path: String,
    val answer: Body<T>?,
    val auth: Auth? = null,
    val params: List<ParamSpec> = emptyList(),
    val errors: List<VeldErrorType<*>> = emptyList(),
    /** The endpoint's `@timeout`. */
    val timeoutMillis: Long? = null,
    /** Whether the call may be sent again after a `429`. */
    val repeatable: Boolean = false,
) {
    /** The method and the route, never a value: the start of every message. */
    val route: String get() = "$method $path"
}

/** What the client knows of its service. */
internal class ServiceSpec(
    val name: String,
    /** The error a local check raises. */
    val validationError: VeldErrorType<*>? = null,
    /** The digest of the rules this client was generated from (spec/rules.md section 9.7). */
    val rulesDigest: String? = null,
    /** The message key of each rule. */
    val messageKeys: Map<String, String> = emptyMap(),
)

/** Sends the calls of one client. */
internal class ClientCore(private val options: ClientOptions, private val service: ServiceSpec) {
    private val baseUrl = options.baseUrl.trimEnd('/')

    init {
        require(baseUrl.startsWith("http://") || baseUrl.startsWith("https://")) { "baseUrl must be an http or https address" }
    }

    suspend fun <T : Any> call(ep: EndpointSpec<T>, values: Map<String, Json?>, call: CallOptions): T =
        begin(ep, values, call, options.executor).first.await()

    /** Like [call] for a thread that may wait. The work has a thread of its own, so any thread may wait. */
    fun <T : Any> callBlocking(ep: EndpointSpec<T>, values: Map<String, Json?>, call: CallOptions): T {
        val (pending, cancel) = begin(ep, values, call, Workers.shared)
        try {
            return pending.awaitBlocking()
        } catch (e: InterruptedException) {
            cancel.cancel()
            Thread.currentThread().interrupt()
            throw VeldTransportError("${ep.route} was interrupted", e)
        }
    }

    private fun <T : Any> begin(
        ep: EndpointSpec<T>,
        values: Map<String, Json?>,
        call: CallOptions,
        executor: Executor,
    ): Pair<Pending<T>, Cancel> {
        check(ep, values)
        val pending = Pending<T>()
        val cancel = Cancel()
        val limit = Deadline(call.timeoutMillis ?: options.timeoutMillis ?: ep.timeoutMillis ?: DEFAULT_TIMEOUT)
        val timer = Workers.timer.schedule({
            pending.complete(Result.failure(timedOut(ep, limit, null)))
            cancel.cancel()
        }, limit.millis, TimeUnit.MILLISECONDS)
        val unlink = call.cancel?.onCancel {
            pending.complete(Result.failure(VeldTransportError("${ep.route} was cancelled")))
            cancel.cancel()
        }
        try {
            executor.execute {
                val outcome = runCatching { exchange(ep, values, call, limit, cancel) }
                timer.cancel(false)
                unlink?.invoke()
                pending.complete(outcome)
            }
        } catch (e: RejectedExecutionException) {
            timer.cancel(false)
            unlink?.invoke()
            pending.complete(Result.failure(VeldTransportError("${ep.route}: the executor refused the call", e)))
        }
        return pending to cancel
    }

    private fun timedOut(ep: EndpointSpec<*>, limit: Deadline, cause: Throwable?) =
        VeldTransportError("${ep.route} timed out after ${limit.millis} ms", cause)

    /** Sends a request and reads the whole answer, waiting out one `429` when that is wanted. */
    private fun <T : Any> exchange(
        ep: EndpointSpec<T>,
        values: Map<String, Json?>,
        call: CallOptions,
        limit: Deadline,
        cancel: Cancel,
    ): T {
        try {
            var (status, text) = round(ep, values, call, limit, cancel)
            if (status == 429 && ep.repeatable && options.retryOnLimit) {
                val wait = retryAfterMillis(text)
                // A wait that does not fit in the time of the call is not waited: the caller hears at once.
                if (wait != null && wait < limit.left() && cancel.sleep(wait)) {
                    val again = round(ep, values, call, limit, cancel)
                    status = again.first
                    text = again.second
                }
            }
            return decode(ep, status, text)
        } catch (e: IOException) {
            if (e is SocketTimeoutException || limit.left() <= 0) throw timedOut(ep, limit, e)
            throw VeldTransportError("${ep.route} failed", e)
        }
    }

    private fun round(
        ep: EndpointSpec<*>,
        values: Map<String, Json?>,
        call: CallOptions,
        limit: Deadline,
        cancel: Cancel,
    ): Pair<Int, String> {
        val request = request(ep, values, call.headers, limit.left(), cancel)
        return options.transport.execute(request).use { response ->
            observe(response, call.onResponse)
            response.status to response.body.readBytes().toString(Charsets.UTF_8)
        }
    }

    /** The `retryAfter` of the problem document of a `429`, in milliseconds. */
    private fun retryAfterMillis(text: String): Long? {
        val body = try {
            Json.parse(text) as? Json.Obj
        } catch (_: JsonParseException) {
            null
        }
        val seconds = ((body?.get("data") as? Json.Obj)?.get("retryAfter") as? Json.Num)?.value ?: return null
        return (seconds.coerceAtLeast(0.0) * 1000).toLong()
    }

    private fun <T : Any> decode(ep: EndpointSpec<T>, status: Int, text: String): T {
        val body = try {
            if (text.isBlank()) null else Json.parse(text)
        } catch (e: JsonParseException) {
            throw VeldTransportError("${ep.route}: response body is not valid JSON (HTTP $status)", e)
        }
        if (status !in 200..299) throw errorOf(ep, status, body)
        @Suppress("UNCHECKED_CAST")
        val answer = ep.answer ?: return Unit as T
        if (body == null) throw VeldTransportError("${ep.route}: empty response body")
        return read(ep, answer, body)
    }

    private fun <T : Any> read(ep: EndpointSpec<*>, answer: Body<T>, body: Json): T =
        Wire.decode(answer.schema, body, answer.codec::read) { "${ep.route}: response body does not match the contract" }

    /** The typed error of a problem document, or [VeldHttpError] when the endpoint does not declare it. */
    fun errorOf(ep: EndpointSpec<*>, status: Int, body: Json?): RuntimeException {
        val problem = body as? Json.Obj
        val sig = (problem?.get("type") as? Json.Str)?.value
        val type = ep.errors.firstOrNull { it.sig == sig }
        if (problem == null || type == null) return VeldHttpError(status, body)
        val op = (problem["operation"] as? Json.Str)?.value ?: ep.sig
        val told = (problem["status"] as? Json.Num)?.value?.toInt() ?: 0
        val error = try {
            type.decode(problem["data"] ?: Json.obj(), if (told == 0) status else told, op)
        } catch (_: VeldTransportError) {
            return VeldHttpError(status, body)
        }
        error.violations = Violation.list(problem["violations"])
        return error
    }

    /** Builds a request. [accept] and [extra] are what a stream adds. */
    fun request(
        ep: EndpointSpec<*>,
        values: Map<String, Json?>,
        added: Map<String, String>,
        timeoutMillis: Long,
        cancel: Cancel,
        streaming: Boolean = false,
        extra: Map<String, String> = emptyMap(),
    ): TransportRequest {
        if (cancel.isCancelled) throw VeldTransportError("${ep.route} was cancelled")
        val body = ep.params.firstOrNull { it.binding == Binding.BODY }?.let { p ->
            values[p.name]?.let { Wire.prepare(p.schema, it, request = true).canonical().toByteArray(Charsets.UTF_8) }
        }
        val headers = LinkedHashMap<String, String>()
        headers["accept"] = if (streaming) "text/event-stream" else "application/json"
        for ((name, value) in options.headers?.invoke().orEmpty() + added + extra) headers[name.lowercase()] = value
        for (p in ep.params) {
            val value = values[p.name]
            if (p.binding == Binding.HEADER && value != null) headers[p.key.lowercase()] = Url.text(value)
        }
        authorize(ep, headers)
        if (body != null) headers["content-type"] = "application/json"
        val url = baseUrl + Url.path(ep, values) + Url.query(Url.pairs(ep, values))
        return TransportRequest(ep.method, url, headers, body, timeoutMillis, streaming, cancel)
    }

    private fun authorize(ep: EndpointSpec<*>, headers: MutableMap<String, String>) {
        when (val auth = ep.auth) {
            null -> return
            is Auth.Bearer -> options.bearer?.let { headers["authorization"] = "Bearer ${it()}" }
            is Auth.Basic -> options.basic?.let {
                val who = it()
                val pair = "${who.username}:${who.password}".toByteArray(Charsets.UTF_8)
                headers["authorization"] = "Basic ${VeldBytes(pair).toBase64()}"
            }
            is Auth.ApiKey -> options.apiKey?.let { headers[auth.header.lowercase()] = it() }
        }
    }

    /** Tells the caller about an answer, and remembers which rules the server runs. */
    fun observe(response: TransportResponse, listener: ((ResponseInfo) -> Unit)?) {
        // #if rules
        observeRules(response.headers["veld-rules"])
        // #endif
        listener?.invoke(ResponseInfo(response.status, response.headers))
    }

    /** Checks a request before it is sent, and raises the contract's `ValidationError` for a bad one. */
    fun check(ep: EndpointSpec<*>, values: Map<String, Json?>) {
        if (!options.validate) return
        val issues = ArrayList<Issue>()
        for (p in ep.params) {
            val value = values[p.name]
            when {
                value != null -> issues.addAll(Wire.validateRequest(p.schema, value, p.location))
                !p.optional -> issues.add(Issue(p.location, "required", "is required"))
            }
        }
        if (issues.isNotEmpty()) throw refused(ep, issues, emptyList())
        // #if rules
        if (!options.checkRules || !rulesTrusted()) return
        val found = ep.params.filter { it.binding == Binding.BODY || it.binding == Binding.QUERY_OBJECT }.flatMap { p ->
            values[p.name]?.let { RuleWalk.check(p.schema, it, RuleMode.REQUEST, null, p.location) }.orEmpty()
        }
        if (found.isNotEmpty()) throw brokenRules(ep, found)
        // #endif
    }

    private fun refused(ep: EndpointSpec<*>, issues: List<Issue>, violations: List<Violation>): RuntimeException {
        val type = service.validationError ?: return VeldTransportError("${ep.route}: the request is not valid", null, issues)
        val wire = issues.map { Json.obj("path" to Json.of(it.path), "code" to Json.of(it.code), "message" to Json.of(it.message)) }
        val error = type.create(Json.obj("issues" to Json.array(wire)), type.defaultStatus, ep.sig)
        error.violations = violations
        error.isLocal = true
        return error
    }
    // #if sse

    /** A Server-Sent Events call; the connection opens later, a bad request fails now. */
    fun <T : Any> stream(ep: EndpointSpec<T>, values: Map<String, Json?>, stream: StreamOptions): VeldStream<T> {
        check(ep, values)
        return VeldStream(this, options, ep, values, stream)
    }
    // #endif
    // #if ws

    /** A WebSocket call; [message] describes what the caller sends. */
    fun <I : Any, O : Any> channel(
        ep: EndpointSpec<O>,
        message: Body<I>?,
        values: Map<String, Json?>,
        channel: ChannelOptions,
    ): VeldChannel<I, O> {
        check(ep, values)
        return VeldChannel(this, options, ep, message, values, channel).open()
    }

    /** Checks a message about to be sent like a request body. */
    fun checkMessage(ep: EndpointSpec<*>, schema: Schema, message: Json) {
        if (!options.validate) return
        val issues = Wire.validateRequest(schema, message, "message")
        if (issues.isNotEmpty()) throw refused(ep, issues, emptyList())
        // #endif
        // #if ws_rules
        if (!options.checkRules || !rulesTrusted()) return
        val found = RuleWalk.check(schema, message, RuleMode.REQUEST, null, "message")
        if (found.isNotEmpty()) throw brokenRules(ep, found)
        // #endif
        // #if ws
    }

    /** The address of a WebSocket. It has no headers a browser could set, so everything is in the query. */
    fun webSocketUrl(ep: EndpointSpec<*>, values: Map<String, Json?>): String {
        val pairs = Url.pairs(ep, values).toMutableList()
        for (p in ep.params) {
            val value = values[p.name]
            if (p.binding == Binding.HEADER && value != null) pairs.add(p.key to Url.text(value))
        }
        when (ep.auth) {
            null -> Unit
            is Auth.Bearer -> options.bearer?.let { pairs.add("access_token" to it()) }
            is Auth.ApiKey -> options.apiKey?.let { pairs.add("api_key" to it()) }
            is Auth.Basic -> throw VeldTransportError("${ep.route}: basic auth cannot be sent on a WebSocket")
        }
        return "ws" + baseUrl.removePrefix("http") + Url.path(ep, values) + Url.query(pairs)
    }
    // #endif
    // #if rules

    private fun brokenRules(ep: EndpointSpec<*>, found: List<Violation>): RuntimeException {
        val issues = found.map { Issue(it.path, if (it.error == null) "rule" else "rule_error", it.message) }
        return refused(ep, issues, found.map { it.copy(messageKey = service.messageKeys[it.rule]) })
    }

    @Volatile
    private var serverDigest: String? = null
    private val reported = ConcurrentHashMap.newKeySet<String>()

    /** Local checks reject only while the server is known to run the same rules (spec/rules.md section 9.7). */
    private fun rulesTrusted(): Boolean = service.rulesDigest == null || service.rulesDigest == serverDigest

    private fun observeRules(digest: String?) {
        val own = service.rulesDigest ?: return
        serverDigest = digest
        if (digest == null || digest == own || !reported.add(digest)) return
        try {
            options.onContractMismatch?.invoke(ContractMismatch(service.name, own, digest))
        } catch (_: RuntimeException) {
            // A failing listener must not change the outcome of the call.
        }
    }
    // #endif

    companion object {
        const val DEFAULT_TIMEOUT = 30_000L
    }
}

/** The time a call has. */
internal class Deadline(val millis: Long) {
    private val end = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(millis)

    fun left(): Long = TimeUnit.NANOSECONDS.toMillis(end - System.nanoTime())
}

/** The parts of a URL, escaped like `encodeURIComponent`. */
internal object Url {
    private const val SAFE = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_.!~*'()"
    private val PLACEHOLDER = Regex("\\{([^}]+)\\}")

    /** The text of a scalar in a path, a query or a header. */
    fun text(value: Json): String = if (value is Json.Str) value.value else value.canonical()

    fun path(ep: EndpointSpec<*>, values: Map<String, Json?>): String =
        PLACEHOLDER.replace(ep.path) { hit -> Regex.escapeReplacement(escape(text(values[hit.groupValues[1]] ?: Json.Str("")))) }

    /** The query, sorted by key; a list repeats its key. */
    fun pairs(ep: EndpointSpec<*>, values: Map<String, Json?>): List<Pair<String, String>> {
        val out = ArrayList<Pair<String, String>>()
        for (p in ep.params) {
            val value = values[p.name] ?: continue
            when (p.binding) {
                Binding.QUERY -> add(out, p.name, value)
                Binding.QUERY_OBJECT -> {
                    val prepared = Wire.prepare(p.schema, value, request = true) as? Json.Obj ?: continue
                    for ((key, x) in prepared.members) add(out, key, x)
                }
                else -> continue
            }
        }
        return out.sortedBy { it.first }
    }

    private fun add(out: MutableList<Pair<String, String>>, key: String, value: Json) {
        if (value is Json.Arr) value.items.forEach { out.add(key to text(it)) } else out.add(key to text(value))
    }

    fun query(pairs: List<Pair<String, String>>): String =
        if (pairs.isEmpty()) "" else pairs.joinToString("&", "?") { (key, value) -> "${escape(key)}=${escape(value)}" }

    private fun escape(text: String): String {
        val out = StringBuilder()
        for (byte in text.toByteArray(Charsets.UTF_8)) {
            val c = (byte.toInt() and 0xff).toChar()
            if (c in SAFE) out.append(c) else out.append('%').append(c.code.toString(16).uppercase().padStart(2, '0'))
        }
        return out.toString()
    }
}
// #if version

/** The version a write expects, for `If-Match`: `IfMatch.version(3)`, or [ANY] for whatever is there. */
public class IfMatch private constructor(private val header: String) {
    /** The value of the header. */
    override fun toString(): String = header

    override fun equals(other: Any?): Boolean = other is IfMatch && other.header == header

    override fun hashCode(): Int = header.hashCode()

    public companion object {
        /** Matches any version. */
        @JvmField
        public val ANY: IfMatch = IfMatch("*")

        /** Matches one version. */
        @JvmStatic
        public fun version(version: Long): IfMatch = IfMatch("\"$version\"")

        /** Matches the version an answer had: its [ResponseInfo.etag]. */
        @JvmStatic
        public fun etag(etag: String): IfMatch = IfMatch(etag)
    }
}
// #endif
