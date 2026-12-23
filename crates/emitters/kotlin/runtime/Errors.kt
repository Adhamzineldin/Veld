package dev.veld.runtime

/**
 * An error the contract declares. [sig] is the signature of its declaration and [op] the signature of
 * the endpoint that raised it. Two errors are equal when signature, operation and canonical data are,
 * also when they come from separately generated packages; `is` does not see that, `X.matches(e)` does.
 */
public abstract class VeldError internal constructor(
    /** The signature of the declaration. */
    public val sig: String,
    /** The name of the declaration. */
    public val title: String,
    /** The HTTP status. */
    public val status: Int,
    /** The signature of the operation, or `null` for an error nobody raised yet. */
    public val op: String?,
) : RuntimeException(title), VeldValue {
    /** The typed data of the error. */
    public abstract val data: Any

    /** The violated rules the answer named; empty when it named none. */
    public var violations: List<Violation> = emptyList()
        internal set

    /** Whether this client raised the error itself, before it sent anything. */
    public var isLocal: Boolean = false
        internal set

    override fun veldSig(): String = sig

    override fun equals(other: Any?): Boolean = Veld.same(this, other)

    override fun hashCode(): Int = 31 * (31 * sig.hashCode() + (op?.hashCode() ?: 0)) + veldCanonical().hashCode()
}

/** The companion of every generated error. */
public abstract class VeldErrorType<E : VeldError> internal constructor(
    /** The signature of the declaration (spec/ir.md section 5). */
    public val sig: String,
    /** The HTTP status of the declaration. */
    public val defaultStatus: Int,
) {
    internal abstract val schema: Schema

    internal abstract fun create(data: Json, status: Int, op: String?): E

    /** Reads the `data` of a problem document. Throws [VeldTransportError] when it is not what the contract says. */
    internal fun decode(data: Json, status: Int, op: String?): E =
        Wire.decode(schema, data, { create(it, status, op) }) { "the data of `$sig` does not match the contract" }

    /**
     * Whether [error] is this error, also when it comes from a separately generated package. With
     * [service] (`NotFound.matches(e, OrdersClient)`), only an error that service raised matches.
     */
    @JvmOverloads
    public fun matches(error: Any?, service: ServiceRef? = null): Boolean {
        val found = error?.let(Identity::of) ?: return false
        return found.sig == sig && (service == null || found.op == null || service.raised(found.op))
    }
}

/** A service of the contract: the companion of its client. [prefix] starts the signature of its operations. */
public abstract class ServiceRef internal constructor(private val prefix: String) {
    internal fun raised(op: String): Boolean = op.startsWith(prefix)
}

/** An answer that is not a success and not an error the endpoint declares. */
public class VeldHttpError(
    /** The HTTP status. */
    public val status: Int,
    /** The body, or `null` when it was empty. */
    public val body: Json?,
) : RuntimeException("HTTP $status")

/**
 * There is no usable answer: the network failed, the time was up, the call was cancelled, or the body
 * is not what the contract says. The message names the route of the endpoint, never a value.
 */
public class VeldTransportError @JvmOverloads constructor(
    message: String,
    cause: Throwable? = null,
    /** What was wrong with the body, when that is the reason. */
    public val issues: List<Issue> = emptyList(),
) : RuntimeException(message, cause)

/** One violated rule on one value (spec/rules.md section 7). */
public data class Violation(
    /** The id of the rule. */
    public val rule: String,
    /** The path of the value that carries the rule. */
    public val path: String,
    /** The wire names of the fields the rule reads. */
    public val fields: List<String>,
    /** The message of the rule. */
    public val message: String,
    /** `overflow`, `division_by_zero` or `non_finite` when the rule could not be evaluated. */
    public val error: String? = null,
    /** The key of the message in the catalogs of the contract, when it has any. */
    public val messageKey: String? = null,
) {
    internal companion object {
        /** Reads the `violations` of a problem document; a malformed member becomes empty. */
        fun list(json: Json?): List<Violation> = (json as? Json.Arr)?.items.orEmpty().map { item ->
            val o = item as? Json.Obj
            val text = { key: String -> (o?.get(key) as? Json.Str)?.value }
            Violation(
                rule = text("rule").orEmpty(),
                path = text("path").orEmpty(),
                fields = (o?.get("fields") as? Json.Arr)?.items.orEmpty().mapNotNull { (it as? Json.Str)?.value },
                message = text("message").orEmpty(),
                error = text("error"),
                messageKey = text("messageKey"),
            )
        }
    }
}
