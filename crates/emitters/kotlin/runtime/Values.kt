package dev.veld.runtime

import java.util.Base64

/** A value of a declared type: it knows its signature and its canonical bytes. */
public interface VeldValue {
    /** The signature of the declaration. */
    public fun veldSig(): String

    /** The canonical text of the value (RFC 8785, defaults applied). */
    public fun veldCanonical(): String
}

/** Bytes that compare by content; padded base64 on the wire. */
public class VeldBytes(bytes: ByteArray) {
    private val content = bytes.copyOf()

    /** The number of bytes. */
    public val size: Int get() = content.size

    /** A copy of the bytes. */
    public fun toByteArray(): ByteArray = content.copyOf()

    /** Padded standard base64. */
    public fun toBase64(): String = Base64.getEncoder().encodeToString(content)

    override fun equals(other: Any?): Boolean = other is VeldBytes && content.contentEquals(other.content)

    override fun hashCode(): Int = content.contentHashCode()

    /** The size only: bytes may be large or private. */
    override fun toString(): String = "VeldBytes(${content.size} bytes)"

    public companion object {
        /** Reads padded standard base64. */
        @JvmStatic
        public fun fromBase64(text: String): VeldBytes = VeldBytes(Base64.getDecoder().decode(text))
    }
}

/** One page of a list. [page] and [size] are what the server used, [total] counts every item. */
public data class Page<out T>(
    public val items: List<T>,
    public val total: Long,
    public val page: Int,
    public val size: Int,
)

/** A move of a state machine that waits: [millis] is how long a value must have been in [from]. */
public data class TimedMove<S>(
    public val from: S,
    public val to: S,
    public val millis: Long,
)

/** Equality and canonical bytes of values, also of separately generated packages. */
public object Veld {
    /**
     * Whether two values are the same (spec/ir.md section 5.4): the same signature, for errors the
     * same operation, and the same canonical bytes. The classes may come from two generated packages.
     */
    @JvmStatic
    public fun same(a: Any?, b: Any?): Boolean {
        if (a === b) return true
        if (a == null || b == null) return false
        val left = Identity.of(a)
        val right = Identity.of(b)
        if (left != null || right != null) return left != null && left == right
        return when {
            a is List<*> && b is List<*> -> a.size == b.size && a.indices.all { same(a[it], b[it]) }
            a is Map<*, *> && b is Map<*, *> -> a.keys == b.keys && a.keys.all { same(a[it], b[it]) }
            else -> a == b
        }
    }

    /** The canonical text of a generated value. Throws [IllegalArgumentException] for anything else. */
    @JvmStatic
    public fun canonical(value: Any): String =
        Identity.of(value)?.canonical ?: throw IllegalArgumentException("not a value of a generated type")
}

/** What [Veld.same] compares. A value of another generated package is read by its method names. */
internal data class Identity(val sig: String, val op: String?, val canonical: String) {
    companion object {
        fun of(value: Any): Identity? {
            if (value is VeldValue) {
                return Identity(value.veldSig(), (value as? VeldError)?.op, value.veldCanonical())
            }
            val sig = text(value, "veldSig") ?: return null
            return Identity(sig, text(value, "getOp"), text(value, "veldCanonical") ?: return null)
        }

        private fun text(value: Any, method: String): String? = try {
            value.javaClass.getMethod(method).invoke(value) as? String
        } catch (_: ReflectiveOperationException) {
            null
        }
    }
}
