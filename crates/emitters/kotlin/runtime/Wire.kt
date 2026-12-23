package dev.veld.runtime

import java.math.BigInteger
import java.time.DateTimeException
import java.time.LocalDate
import java.util.concurrent.ConcurrentHashMap
import java.util.regex.Pattern

/** One problem with the shape or a constraint of a request. */
public data class Issue(
    /** Where the problem is, for example `body.items[0].sku`. */
    public val path: String,
    /** A stable code such as `required` or `min_length`. */
    public val code: String,
    /** The text for people. */
    public val message: String,
)

/** Checks and prepares wire values by their [Schema]. */
internal object Wire {
    /** The problems of a value about to be sent: its shape and its constraints. */
    fun validateRequest(schema: Schema, value: Json, path: String): List<Issue> =
        Checker(request = true).also { it.check(schema, value, path) }.issues

    /**
     * Reads an answer: checks its shape, not its constraints (a server may have relaxed them),
     * applies the defaults and decodes it. Throws [VeldTransportError] with the text of [failure].
     * A value that is not an answer ([local]) may lack what only the server sets.
     */
    fun <T : Any> decode(schema: Schema, value: Json, read: (Json) -> T, local: Boolean = false, failure: () -> String): T {
        val issues = Checker(request = false, local).also { it.check(schema, value, "$") }.issues
        if (issues.isEmpty()) {
            try {
                return read(prepare(schema, value, request = false))
            } catch (e: IllegalArgumentException) {
                throw VeldTransportError(failure(), e)
            }
        }
        throw VeldTransportError("${failure()} (${issues[0].code}: ${issues[0].message})", null, issues)
    }

    /**
     * Applies the defaults. A value for a request also loses what only the server sets: read-only,
     * tenant and derived members.
     */
    fun prepare(schema: Schema, value: Json, request: Boolean): Json {
        val s = schema.resolve()
        return when {
            value is Json.Arr && s.kind == Schema.Kind.LIST -> Json.Arr(value.items.map { prepare(s.element(), it, request) })
            value !is Json.Obj -> value
            s.kind == Schema.Kind.MAP -> Json.Obj(value.members.mapValues { prepare(s.element(), it.value, request) })
            s.kind == Schema.Kind.PAGE -> page(s, value, request)
            s.kind == Schema.Kind.OBJECT -> obj(s, value, request)
            s.kind == Schema.Kind.UNION -> {
                val (label, arm) = s.armOf(value) ?: return value
                val body = prepare(arm, value, request) as? Json.Obj ?: return value
                Json.Obj(body.members + (s.discriminator to Json.Str(label)))
            }
            else -> value
        }
    }

    private fun page(s: Schema, value: Json.Obj, request: Boolean): Json = Json.Obj(
        value.members.mapValues { (key, x) -> if (key == "items") prepare(Schema.list(s.element()), x, request) else x },
    )

    private fun obj(s: Schema, value: Json.Obj, request: Boolean): Json {
        val out = LinkedHashMap<String, Json>()
        for (f in s.fields) {
            if (request && f.serverSet) continue
            val x = present(f, value) ?: f.default ?: continue
            out[f.wire] = prepare(f.type, x, request)
        }
        return Json.Obj(out)
    }

    /** The member of an object; `null` in place of an optional member counts as absent. */
    fun present(f: Schema.Field, value: Json.Obj): Json? {
        val x = value[f.wire]
        val absent = x is Json.Null && (f.optional || f.default != null) && f.type.resolve().kind != Schema.Kind.JSON
        return if (absent) null else x
    }
}

/** Checks the shape, and in a [request] the constraints. A [local] value may lack what only the server sets. */
private class Checker(private val request: Boolean, private val local: Boolean = request) {
    val issues = ArrayList<Issue>()

    private fun push(path: String, code: String, message: String) {
        issues.add(Issue(path, code, message))
    }

    fun check(schema: Schema, v: Json, path: String) {
        val s = schema.resolve()
        when (s.kind) {
            Schema.Kind.ENUM -> if (v !is Json.Str || v.value !in s.values) {
                push(path, "enum", "must be one of " + s.values.joinToString(", "))
            }
            Schema.Kind.LIST -> if (v is Json.Arr) {
                bounds(s, v, path)
                v.items.forEachIndexed { i, x -> check(s.element(), x, "$path[$i]") }
            } else {
                push(path, "type", "must be an array")
            }
            Schema.Kind.MAP, Schema.Kind.PAGE, Schema.Kind.OBJECT -> if (v is Json.Obj) {
                members(s, v, path)
            } else {
                push(path, "type", "must be an object")
            }
            Schema.Kind.UNION -> {
                val arm = s.armOf(v)?.second
                if (arm != null) {
                    check(arm, v, path)
                } else {
                    val labels = s.arms.joinToString(", ") { it.label }
                    push("$path.${s.discriminator}", "discriminator", "must be one of $labels")
                }
            }
            else -> if (Scalars.ok(s.kind, v)) {
                bounds(s, v, path)
            } else {
                push(path, "type", "must be a valid ${s.kind.label}")
            }
        }
    }

    private fun members(s: Schema, v: Json.Obj, path: String) {
        when (s.kind) {
            Schema.Kind.MAP -> {
                bounds(s, v, path)
                for ((key, x) in v.members) check(s.element(), x, "$path.$key")
            }
            Schema.Kind.PAGE -> {
                check(Schema.list(s.element()), v["items"] ?: Json.Null, "$path.items")
                check(Schema.LONG, v["total"] ?: Json.Null, "$path.total")
                check(Schema.INT, v["page"] ?: Json.Null, "$path.page")
                check(Schema.INT, v["size"] ?: Json.Null, "$path.size")
            }
            else -> for (f in s.fields) member(f, v, "$path.${f.wire}")
        }
    }

    private fun member(f: Schema.Field, v: Json.Obj, path: String) {
        // The server computes a derived member: what a caller holds for it is not the caller's to get right.
        if (f.derived && request) return
        val x = Wire.present(f, v)
        when {
            x != null -> check(f.type, x, path)
            !f.optional && f.default == null && !f.derived && !(local && f.serverSet) ->
                push(path, "required", "is required")
        }
    }

    private fun bounds(s: Schema, v: Json, path: String) {
        if (!request) return
        val b = s.bounds
        if (v is Json.Num) {
            if (b.min != null && v.value < b.min) push(path, "min", "must be at least ${JsonWriter.number(b.min)}")
            if (b.max != null && v.value > b.max) push(path, "max", "must be at most ${JsonWriter.number(b.max)}")
            return
        }
        val length = when (v) {
            is Json.Str -> v.value.codePointCount(0, v.value.length)
            is Json.Arr -> v.items.size
            is Json.Obj -> v.members.size
            else -> return
        }
        if (b.minLength != null && length < b.minLength) {
            push(path, "min_length", "length must be at least ${b.minLength}")
        }
        if (b.maxLength != null && length > b.maxLength) {
            push(path, "max_length", "length must be at most ${b.maxLength}")
        }
        if (v !is Json.Str) return
        if (b.pattern != null && !Patterns.find(b.pattern, v.value)) push(path, "pattern", "must match ${b.pattern}")
        if (b.format != null && !Formats.ok(b.format, v.value)) push(path, "format", "must be a valid ${b.format}")
    }
}

/** The patterns of the contract, compiled once each. */
internal object Patterns {
    private val compiled = ConcurrentHashMap<String, Pattern>()

    /** Whether [regex] matches anywhere in [text] (spec/language.md section 7.1). */
    fun find(regex: String, text: String): Boolean =
        compiled.getOrPut(regex) { Pattern.compile(regex) }.matcher(text).find()
}

/** The shapes of the scalars on the wire. */
private object Scalars {
    private val DATE = Regex("(\\d{4})-(\\d{2})-(\\d{2})")
    private val DATETIME = Regex("\\d{4}-\\d{2}-\\d{2}T\\d{2}:\\d{2}:\\d{2}(\\.\\d+)?(Z|[+-]\\d{2}:\\d{2})")
    private val TIME = Regex("([01]\\d|2[0-3]):[0-5]\\d:[0-5]\\d(\\.\\d+)?")
    private val UUID = Regex("[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}")
    private val DECIMAL = Regex("-?\\d+(\\.\\d+)?")
    private val LONG = Regex("-?\\d{1,19}")
    private val LONGS = BigInteger.valueOf(Long.MIN_VALUE)..BigInteger.valueOf(Long.MAX_VALUE)

    fun ok(kind: Schema.Kind, v: Json): Boolean = when (kind) {
        Schema.Kind.JSON -> true
        Schema.Kind.BOOL -> v is Json.Bool
        Schema.Kind.FLOAT -> v is Json.Num && !v.value.isNaN() && !v.value.isInfinite()
        Schema.Kind.INT ->
            v is Json.Num && v.value == Math.rint(v.value) && v.value in Int.MIN_VALUE.toDouble()..Int.MAX_VALUE.toDouble()
        else -> v is Json.Str && textOk(kind, v.value)
    }

    private fun textOk(kind: Schema.Kind, s: String): Boolean = when (kind) {
        Schema.Kind.STRING -> true
        Schema.Kind.LONG -> LONG.matches(s) && BigInteger(s) in LONGS
        Schema.Kind.DECIMAL -> DECIMAL.matches(s)
        Schema.Kind.DATE -> DATE.matches(s) && parses(s, LocalDate::parse)
        Schema.Kind.DATETIME -> DATETIME.matches(s) && parses(s, Texts::instant)
        Schema.Kind.TIME -> TIME.matches(s)
        Schema.Kind.UUID -> UUID.matches(s)
        Schema.Kind.BYTES -> base64(s)
        else -> false
    }

    private fun parses(text: String, read: (String) -> Any?): Boolean = try {
        read(text) != null
    } catch (_: DateTimeException) {
        false
    }

    /** Padded standard base64, checked by hand so that a long text costs nothing extra. */
    private fun base64(s: String): Boolean {
        if (s.length % 4 != 0) return false
        val end = s.length - s.takeLast(2).count { it == '=' }
        return (0 until end).all { s[it] in 'A'..'Z' || s[it] in 'a'..'z' || s[it] in '0'..'9' || s[it] == '+' || s[it] == '/' }
    }
}

/** The formats of `@format`. */
private object Formats {
    private const val LABEL = "[A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?"
    private val EMAIL = Regex("[^\\s@]+@[^\\s@.]+(\\.[^\\s@.]+)+")
    private val URI = Regex("[A-Za-z][A-Za-z0-9+.-]*:\\S*")
    private val HOST = Regex("(?=.{1,253}$)$LABEL(\\.$LABEL)*")
    private val IPV4_PART = Regex("0|[1-9]\\d{0,2}")
    private val IPV6_CHARS = Regex("[0-9a-fA-F:.]+")
    private val HEX_GROUP = Regex("[0-9a-fA-F]{1,4}")

    fun ok(format: String, s: String): Boolean = when (format) {
        "email" -> EMAIL.matches(s)
        "uri" -> URI.matches(s)
        "hostname" -> HOST.matches(s)
        "ipv4" -> ipv4(s)
        "ipv6" -> ipv6(s)
        else -> true
    }

    private fun ipv4(s: String): Boolean {
        val parts = s.split('.')
        return parts.size == 4 && parts.all { IPV4_PART.matches(it) && it.toInt() <= 255 }
    }

    private fun ipv6(s: String): Boolean {
        val halves = s.split("::")
        if (!IPV6_CHARS.matches(s) || halves.size > 2) return false
        val groups = halves.filter { it.isNotEmpty() }.flatMap { it.split(':') }
        var count = 0
        groups.forEachIndexed { i, group ->
            count += when {
                i == groups.size - 1 && '.' in group && ipv4(group) -> 2
                HEX_GROUP.matches(group) -> 1
                else -> return false
            }
        }
        return if (halves.size == 2) count <= 7 else count == 8
    }
}
