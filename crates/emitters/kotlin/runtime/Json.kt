package dev.veld.runtime

import java.math.BigDecimal
import java.math.MathContext
import java.math.RoundingMode

/** A JSON value: the wire form of everything a client sends and receives, and the type `json`. */
public sealed class Json {
    /** JSON `null`. */
    public object Null : Json()

    /** `true` or `false`. */
    public data class Bool(public val value: Boolean) : Json() {
        override fun toString(): String = super.toString()
    }

    /** A number, as the double every JSON reader agrees on. */
    public data class Num(public val value: Double) : Json() {
        override fun toString(): String = super.toString()
    }

    /** A string. */
    public data class Str(public val value: String) : Json() {
        override fun toString(): String = super.toString()
    }

    /** An array. */
    public data class Arr(public val items: List<Json>) : Json() {
        override fun toString(): String = super.toString()
    }

    /** An object; the members keep their order. */
    public data class Obj(public val members: Map<String, Json>) : Json() {
        /** The member [key], or `null` when it is absent. */
        public operator fun get(key: String): Json? = members[key]

        /** The member [key], which the schema requires. */
        internal fun <T : Any> req(key: String, codec: VeldCodec<T>): T =
            codec.read(members[key] ?: throw IllegalArgumentException("missing member `$key`"))

        /** The member [key], or `null` when it is absent. */
        internal fun <T : Any> opt(key: String, codec: VeldCodec<T>): T? = members[key]?.let(codec::read)

        override fun toString(): String = super.toString()
    }

    /** The canonical text (RFC 8785): members sorted, numbers in their shortest form. */
    public fun canonical(): String = StringBuilder().also { JsonWriter.write(this, it, sorted = true) }.toString()

    /** The JSON text, members in their own order. */
    override fun toString(): String = StringBuilder().also { JsonWriter.write(this, it, sorted = false) }.toString()

    public companion object {
        /** A string, or [Null]. */
        @JvmStatic
        public fun of(value: String?): Json = if (value == null) Null else Str(value)

        /** A number. */
        @JvmStatic
        public fun of(value: Double): Json = Num(value)

        /** A number. */
        @JvmStatic
        public fun of(value: Int): Json = Num(value.toDouble())

        /** A boolean. */
        @JvmStatic
        public fun of(value: Boolean): Json = Bool(value)

        /** An array. */
        @JvmStatic
        public fun array(items: List<Json>): Json = Arr(items)

        /** An object of [members], without the ones whose value is `null` in Kotlin. */
        @JvmStatic
        public fun obj(vararg members: Pair<String, Json?>): Obj {
            val out = LinkedHashMap<String, Json>()
            for ((key, value) in members) {
                if (value != null) out[key] = value
            }
            return Obj(out)
        }

        /** Parses one JSON document (RFC 8259, strict). Throws [JsonParseException]. */
        @JvmStatic
        public fun parse(text: String): Json = JsonParser(text).document()
    }
}

/** The text is not a JSON document. The message has the offset, never the text. */
public class JsonParseException internal constructor(message: String) : RuntimeException(message)

/** A strict RFC 8259 parser. */
private class JsonParser(private val text: String) {
    private var pos = 0

    fun document(): Json {
        skipWhitespace()
        val value = value(0)
        skipWhitespace()
        if (pos != text.length) throw error("unexpected trailing content")
        return value
    }

    private fun error(message: String) = JsonParseException("$message at offset $pos")

    private fun skipWhitespace() {
        while (pos < text.length && text[pos] in " \t\n\r") pos++
    }

    private fun value(depth: Int): Json {
        if (depth > MAX_DEPTH) throw error("nesting is too deep")
        if (pos >= text.length) throw error("unexpected end of input")
        return when (text[pos]) {
            '{' -> obj(depth)
            '[' -> array(depth)
            '"' -> Json.Str(string())
            't' -> literal("true", Json.Bool(true))
            'f' -> literal("false", Json.Bool(false))
            'n' -> literal("null", Json.Null)
            else -> number()
        }
    }

    private fun literal(word: String, value: Json): Json {
        if (!text.startsWith(word, pos)) throw error("invalid literal")
        pos += word.length
        return value
    }

    private fun obj(depth: Int): Json {
        pos++
        val members = LinkedHashMap<String, Json>()
        skipWhitespace()
        if (peek() == '}') {
            pos++
            return Json.Obj(members)
        }
        while (true) {
            skipWhitespace()
            if (peek() != '"') throw error("expected a string key")
            val key = string()
            skipWhitespace()
            if (peek() != ':') throw error("expected ':'")
            pos++
            skipWhitespace()
            members[key] = value(depth + 1)
            skipWhitespace()
            if (endOf('}')) return Json.Obj(members)
        }
    }

    private fun array(depth: Int): Json {
        pos++
        val items = ArrayList<Json>()
        skipWhitespace()
        if (peek() == ']') {
            pos++
            return Json.Arr(items)
        }
        while (true) {
            skipWhitespace()
            items.add(value(depth + 1))
            skipWhitespace()
            if (endOf(']')) return Json.Arr(items)
        }
    }

    /** Consumes `,` (false) or the closing character (true). */
    private fun endOf(close: Char): Boolean = when (peek()) {
        close -> true
        ',' -> false
        else -> throw error("expected ',' or '$close'")
    }.also { pos++ }

    private fun peek(): Char? = if (pos < text.length) text[pos] else null

    private fun string(): String {
        pos++
        val out = StringBuilder()
        while (true) {
            val c = peek() ?: throw error("unexpected end of input")
            if (c < ' ') throw error("control character in string")
            pos++
            when (c) {
                '"' -> return out.toString()
                '\\' -> out.append(escape())
                else -> out.append(c)
            }
        }
    }

    private fun escape(): Char {
        val c = peek() ?: throw error("unexpected end of input")
        pos++
        return when (c) {
            '"', '\\', '/' -> c
            'b' -> '\b'
            'f' -> '\u000c'
            'n' -> '\n'
            'r' -> '\r'
            't' -> '\t'
            'u' -> unicode()
            else -> {
                pos--
                throw error("invalid escape")
            }
        }
    }

    private fun unicode(): Char {
        if (pos + 4 > text.length) throw error("truncated unicode escape")
        var code = 0
        for (i in pos until pos + 4) {
            val digit = "0123456789abcdef".indexOf(text[i].lowercaseChar())
            if (digit < 0) throw error("invalid unicode escape")
            code = code * 16 + digit
        }
        pos += 4
        return code.toChar()
    }

    private fun number(): Json {
        val start = pos
        if (peek() == '-') pos++
        if (peek() == '0') {
            pos++
        } else if (!digits()) {
            pos = start
            throw error("invalid value")
        }
        if (peek() == '.') {
            pos++
            if (!digits()) throw error("digits expected after '.'")
        }
        if (peek() == 'e' || peek() == 'E') {
            pos++
            if (peek() == '+' || peek() == '-') pos++
            if (!digits()) throw error("digits expected in exponent")
        }
        val value = text.substring(start, pos).toDouble()
        if (value.isInfinite()) throw error("number out of range")
        return Json.Num(value)
    }

    private fun digits(): Boolean {
        val start = pos
        while (pos < text.length && text[pos] in '0'..'9') pos++
        return pos > start
    }

    private companion object {
        const val MAX_DEPTH = 256
    }
}

/** Writes JSON text; with `sorted` the text is RFC 8785 canonical. */
internal object JsonWriter {
    fun write(value: Json, out: StringBuilder, sorted: Boolean) {
        when (value) {
            is Json.Null -> out.append("null")
            is Json.Bool -> out.append(value.value)
            is Json.Num -> out.append(number(value.value))
            is Json.Str -> string(value.value, out)
            is Json.Arr -> {
                out.append('[')
                value.items.forEachIndexed { i, item ->
                    if (i > 0) out.append(',')
                    write(item, out, sorted)
                }
                out.append(']')
            }
            is Json.Obj -> {
                out.append('{')
                val keys = if (sorted) value.members.keys.sorted() else value.members.keys
                keys.forEachIndexed { i, key ->
                    if (i > 0) out.append(',')
                    string(key, out)
                    out.append(':')
                    write(value.members.getValue(key), out, sorted)
                }
                out.append('}')
            }
        }
    }

    private fun string(s: String, out: StringBuilder) {
        out.append('"')
        for (i in s.indices) {
            val c = s[i]
            when {
                c == '"' -> out.append("\\\"")
                c == '\\' -> out.append("\\\\")
                c == '\b' -> out.append("\\b")
                c == '\u000c' -> out.append("\\f")
                c == '\n' -> out.append("\\n")
                c == '\r' -> out.append("\\r")
                c == '\t' -> out.append("\\t")
                c < ' ' || loneSurrogate(s, i) -> out.append("\\u").append(c.code.toString(16).padStart(4, '0'))
                else -> out.append(c)
            }
        }
        out.append('"')
    }

    private fun loneSurrogate(s: String, i: Int): Boolean = when {
        s[i].isHighSurrogate() -> i + 1 >= s.length || !s[i + 1].isLowSurrogate()
        s[i].isLowSurrogate() -> i == 0 || !s[i - 1].isHighSurrogate()
        else -> false
    }

    /** ECMAScript `Number::toString(10)`; `-0` prints as `0`, NaN and infinities are refused. */
    fun number(v: Double): String {
        require(!v.isNaN() && !v.isInfinite()) { "a JSON number must be finite" }
        if (v == 0.0) return "0"
        val shortest = shortest(Math.abs(v)).stripTrailingZeros()
        val digits = shortest.unscaledValue().toString()
        val k = digits.length
        val n = k - shortest.scale()
        val body = when {
            n in k..21 -> digits + "0".repeat(n - k)
            n in 1..21 -> digits.substring(0, n) + "." + digits.substring(n)
            n in -5..0 -> "0." + "0".repeat(-n) + digits
            else -> {
                val mantissa = if (k == 1) digits else digits.substring(0, 1) + "." + digits.substring(1)
                mantissa + (if (n > 0) "e+" else "e-") + Math.abs(n - 1)
            }
        }
        return if (v < 0) "-$body" else body
    }

    /** The shortest decimal that reads back as exactly [abs]. */
    private fun shortest(abs: Double): BigDecimal {
        val exact = BigDecimal(abs)
        for (precision in 1..16) {
            val rounded = exact.round(MathContext(precision, RoundingMode.HALF_EVEN))
            if (rounded.toDouble() == abs) return rounded
        }
        return exact.round(MathContext(17, RoundingMode.HALF_EVEN))
    }
}
