package dev.veld.runtime

import java.math.BigDecimal
import java.time.Instant
import java.time.LocalDate
import java.time.LocalTime

/** How a value is checked. */
internal enum class RuleMode {
    /** Every rule. */
    FULL,

    /** A value about to be sent: a rule that reads what only the server sets is skipped. */
    REQUEST,

    /** An unfinished value: what it lacks is not an error, and a rule that reads it is skipped. */
    PARTIAL,
}

/** One of the three evaluation errors of spec/rules.md section 3.7. */
internal class RuleError(val kind: String) : RuntimeException(kind, null, false, false) {
    companion object {
        fun overflow() = RuleError("overflow")

        fun divisionByZero() = RuleError("division_by_zero")

        fun nonFinite() = RuleError("non_finite")
    }
}

/** A rule read a member that is absent: a draft lacks it, or a derived field failed. The rule is skipped. */
internal class AbsentValue : RuntimeException(null, null, false, false)

/**
 * A value as a rule reads it: the wire form, member by member, so that a rule sees the same value
 * whatever class holds it. Instants, dates, times and durations are read as whole numbers
 * (milliseconds, days, milliseconds of the day, milliseconds), as spec/rules.md section 3.4 compares them.
 */
internal class RuleValue(private val raw: Any?) {
    /** The member [wire] of a model or a page; absent when the value or the member is. */
    operator fun get(wire: String): RuleValue = RuleValue((raw as? Json.Obj)?.get(wire))

    /** `has(...)`: whether the value is there. */
    val present: Boolean get() = raw != null

    /** The value as it is on the wire. */
    val json: Json get() = read { it }

    val string: String get() = read { (it as Json.Str).value }
    val uuid: String get() = string.lowercase()
    val int: Int get() = read { (it as Json.Num).value.toInt() }
    val long: Long get() = read { (it as Json.Str).value.toLong() }
    val float: Double get() = read { (it as Json.Num).value }
    val bool: Boolean get() = read { (it as Json.Bool).value }
    val decimal: BigDecimal get() = read { BigDecimal((it as Json.Str).value) }
    val date: Long get() = read { LocalDate.parse((it as Json.Str).value).toEpochDay() }
    val datetime: Long get() = read { Texts.instant((it as Json.Str).value).toEpochMilli() }
    val time: Long get() = read { LocalTime.parse(Texts.nanos((it as Json.Str).value)).toNanoOfDay() / 1_000_000 }

    /** This value, which must be there. */
    val given: RuleValue get() = if (present) this else throw AbsentValue()

    /** The number of bytes, items or entries. */
    val size: Int get() = when (raw) {
        null -> throw AbsentValue()
        is Json.Str -> VeldBytes.fromBase64(raw.value).size
        is Json.Arr -> raw.items.size
        is Json.Obj -> raw.members.size
        else -> (raw as List<*>).size
    }

    /** Whether a map has [key]. */
    operator fun contains(key: String): Boolean = read { key in (it as Json.Obj).members }

    /** The items of a list, each read with [item]. */
    fun <T> list(item: RuleValue.() -> T): List<T> = read { json -> (json as Json.Arr).items.map { RuleValue(it).item() } }

    /** The items of a list of models. */
    val items: List<RuleValue> get() = list { this }

    /** A value a rule computed is returned as it is, one from the wire is converted. */
    @Suppress("UNCHECKED_CAST")
    private inline fun <T> read(convert: (Json) -> T): T = when (raw) {
        null -> throw AbsentValue()
        is Json -> convert(raw)
        else -> raw as T
    }

    companion object {
        /** A typed value as a rule reads it; `null` is an absent one. */
        fun <T : Any> of(codec: VeldCodec<T>, value: T?) = RuleValue(value?.let(codec::write))
    }
}

/** Collects the violations of the values it visits. */
internal class RuleRun(val mode: RuleMode, private val flags: ((String) -> Boolean)?) {
    val found = ArrayList<Violation>()
    var path: String = "$"

    /** The members of the object whose derived fields are being computed. */
    var members: MutableMap<String, Json> = LinkedHashMap()

    /**
     * Checks one rule. A rule that reads a [serverSet] field is skipped in a request; a rule behind a
     * [flag] exists only while the flag is on, and is not checked by who cannot ask.
     */
    fun rule(
        id: String,
        name: String,
        fields: List<String>,
        message: String,
        serverSet: Boolean = false,
        flag: String? = null,
        holds: () -> Boolean,
    ) {
        if (serverSet && mode == RuleMode.REQUEST) return
        if (flag != null && (flags == null || !Rules.flag(flags, flag, whenFailed = true))) return
        try {
            if (!holds()) found.add(Violation(id, path, fields, message))
        } catch (e: RuleError) {
            found.add(Violation(id, path, fields, "rule $name could not be evaluated", e.kind))
        } catch (_: AbsentValue) {
            // The cause is reported where the value is missing, not here.
        }
    }

    /** Computes one derived field into [members]; a field whose expression fails stays absent. */
    fun derive(
        id: String,
        name: String,
        wire: String,
        fields: List<String>,
        serverSet: Boolean = false,
        value: () -> Json,
    ) {
        if (serverSet && mode == RuleMode.REQUEST) return
        try {
            members[wire] = value()
        } catch (e: RuleError) {
            found.add(Violation(id, path, fields, "field $name could not be computed", e.kind))
        } catch (_: AbsentValue) {
            // The field stays absent, as what it reads.
        }
    }
}

/** Visits every value inside a value by its schema: derived fields first, then the rules. */
internal object RuleWalk {
    fun check(schema: Schema, value: Json, mode: RuleMode, flags: ((String) -> Boolean)?, path: String = "$"): List<Violation> {
        val run = RuleRun(mode, flags)
        run.path = path
        val prepared = Wire.prepare(schema, value, request = mode == RuleMode.REQUEST)
        val computed = derived(schema, prepared, run)
        rules(schema, computed, run, path)
        return run.found
    }

    fun derive(schema: Schema, value: Json, mode: RuleMode, out: MutableList<Violation>): Json {
        val run = RuleRun(mode, null)
        return derived(schema, Wire.prepare(schema, value, request = false), run).also { out.addAll(run.found) }
    }

    /** The value with its derived fields computed, innermost values first; what it held for them is dropped. */
    private fun derived(schema: Schema, v: Json, run: RuleRun): Json {
        val s = schema.resolve()
        val path = run.path
        val result = when {
            v is Json.Arr && s.kind == Schema.Kind.LIST ->
                Json.Arr(v.items.mapIndexed { i, x -> at(run, "$path[$i]") { derived(s.element(), x, run) } })
            v !is Json.Obj -> v
            s.kind == Schema.Kind.MAP ->
                Json.Obj(v.members.mapValues { (key, x) -> at(run, "$path.$key") { derived(s.element(), x, run) } })
            s.kind == Schema.Kind.PAGE -> Json.Obj(
                v.members.mapValues { (key, x) ->
                    if (key == "items") at(run, "$path.items") { derived(Schema.list(s.element()), x, run) } else x
                },
            )
            s.kind == Schema.Kind.UNION -> {
                val (label, arm) = s.armOf(v) ?: return v
                val body = derived(arm, v, run) as? Json.Obj ?: return v
                Json.Obj(body.members + (s.discriminator to Json.Str(label)))
            }
            s.kind == Schema.Kind.OBJECT -> members(s, v, run)
            else -> v
        }
        run.path = path
        return result
    }

    private fun members(s: Schema, v: Json.Obj, run: RuleRun): Json {
        val out = LinkedHashMap(v.members)
        for (f in s.fields) {
            val x = v[f.wire] ?: continue
            if (f.derived) out.remove(f.wire) else out[f.wire] = at(run, "${run.path}.${f.wire}") { derived(f.type, x, run) }
        }
        val result = Json.Obj(out)
        if (s.derive != null) {
            // The rule value reads `out` itself, so a derived field sees the ones before it.
            run.members = out
            s.derive.invoke(RuleValue(result), run)
        }
        return result
    }

    /** The own rules of an object come before the rules of its members (spec/rules.md section 5.2). */
    private fun rules(schema: Schema, v: Json, run: RuleRun, path: String) {
        val s = schema.resolve()
        run.path = path
        when {
            v is Json.Arr && s.kind == Schema.Kind.LIST ->
                v.items.forEachIndexed { i, x -> rules(s.element(), x, run, "$path[$i]") }
            v !is Json.Obj -> return
            s.kind == Schema.Kind.MAP -> for ((key, x) in v.members) rules(s.element(), x, run, "$path.$key")
            s.kind == Schema.Kind.PAGE -> rules(Schema.list(s.element()), v["items"] ?: return, run, "$path.items")
            s.kind == Schema.Kind.UNION -> rules(s.armOf(v)?.second ?: return, v, run, path)
            s.kind == Schema.Kind.OBJECT -> {
                s.rules?.invoke(RuleValue(v), run)
                for (f in s.fields) v[f.wire]?.let { rules(f.type, it, run, "$path.${f.wire}") }
            }
        }
    }

    private inline fun at(run: RuleRun, path: String, body: () -> Json): Json {
        val before = run.path
        run.path = path
        return body().also { run.path = before }
    }
}

/** The arithmetic and the functions of rule expressions (spec/rules.md sections 3.4 to 3.7). */
internal object Rules {
    private const val DAY = 86_400_000L

    /** A flag as the caller's function answers it; a function that fails counts as [whenFailed]. */
    fun flag(flags: ((String) -> Boolean)?, name: String, whenFailed: Boolean): Boolean = try {
        flags?.invoke(name) ?: whenFailed
    } catch (_: RuntimeException) {
        whenFailed
    }

    private inline fun <T> checked(body: () -> T): T = try {
        body()
    } catch (_: ArithmeticException) {
        throw RuleError.overflow()
    }

    private fun finite(x: Double): Double = if (x.isNaN() || x.isInfinite()) throw RuleError.nonFinite() else x

    fun add(a: Int, b: Int): Int = checked { Math.addExact(a, b) }

    fun add(a: Long, b: Long): Long = checked { Math.addExact(a, b) }

    fun add(a: Double, b: Double): Double = finite(a + b)

    fun sub(a: Int, b: Int): Int = checked { Math.subtractExact(a, b) }

    fun sub(a: Long, b: Long): Long = checked { Math.subtractExact(a, b) }

    fun sub(a: Double, b: Double): Double = finite(a - b)

    fun mul(a: Int, b: Int): Int = checked { Math.multiplyExact(a, b) }

    fun mul(a: Long, b: Long): Long = checked { Math.multiplyExact(a, b) }

    fun mul(a: Double, b: Double): Double = finite(a * b)

    /** Truncates toward zero; the smallest value divided by -1 overflows. */
    fun div(a: Int, b: Int): Int = when {
        b == 0 -> throw RuleError.divisionByZero()
        a == Int.MIN_VALUE && b == -1 -> throw RuleError.overflow()
        else -> a / b
    }

    fun div(a: Long, b: Long): Long = when {
        b == 0L -> throw RuleError.divisionByZero()
        a == Long.MIN_VALUE && b == -1L -> throw RuleError.overflow()
        else -> a / b
    }

    fun div(a: Double, b: Double): Double = if (b == 0.0) throw RuleError.divisionByZero() else finite(a / b)

    /** The sign of the dividend; never overflows. */
    fun rem(a: Int, b: Int): Int = if (b == 0) throw RuleError.divisionByZero() else a % b

    fun rem(a: Long, b: Long): Long = if (b == 0L) throw RuleError.divisionByZero() else a % b

    fun rem(a: Double, b: Double): Double = if (b == 0.0) throw RuleError.divisionByZero() else finite(a % b)

    fun neg(a: Int): Int = checked { Math.negateExact(a) }

    fun neg(a: Long): Long = checked { Math.negateExact(a) }

    /** Two dates apart, in milliseconds. */
    fun daysBetween(a: Long, b: Long): Long = mul(sub(a, b), DAY)

    fun days(n: Number): Long = mul(n.toLong(), DAY)

    fun hours(n: Number): Long = mul(n.toLong(), 3_600_000L)

    fun minutes(n: Number): Long = mul(n.toLong(), 60_000L)

    fun seconds(n: Number): Long = mul(n.toLong(), 1_000L)

    /** The number of code points. */
    fun len(s: String): Int = s.codePointCount(0, s.length)

    fun matches(s: String, regex: String): Boolean = Patterns.find(regex, s)

    /** `x in list`, by value: decimals and floats compare as numbers. */
    fun <T : Any> isIn(x: T, list: List<T>): Boolean = list.any { item ->
        when {
            x is BigDecimal && item is BigDecimal -> x.compareTo(item) == 0
            x is Double && item is Double -> x.toDouble() == item.toDouble()
            else -> x == item
        }
    }

    fun <T> sumInt(list: List<T>, value: (T) -> Int): Int = list.fold(0) { sum, x -> add(sum, value(x)) }

    fun <T> sumLong(list: List<T>, value: (T) -> Long): Long = list.fold(0L) { sum, x -> add(sum, value(x)) }

    fun <T> sumFloat(list: List<T>, value: (T) -> Double): Double = list.fold(0.0) { sum, x -> add(sum, value(x)) }

    fun <T> sumDecimal(list: List<T>, value: (T) -> BigDecimal): BigDecimal =
        list.fold(BigDecimal.ZERO) { sum, x -> sum.add(value(x)) }

    /** A computed value as the wire carries it, for a derived field. */
    fun instant(ms: Long): Instant = Instant.ofEpochMilli(ms)

    fun date(days: Long): LocalDate = LocalDate.ofEpochDay(days)

    fun time(ms: Long): LocalTime = LocalTime.ofNanoOfDay(ms * 1_000_000)
}

/** What a policy decided, and why it said no. */
public data class PolicyVerdict(
    /** Whether the policy permits. */
    public val permitted: Boolean,
    /** The message of the first `forbid` that was true, or `not permitted`; `null` when permitted. */
    public val message: String? = null,
    /** The key of that message in the catalogs of the contract. */
    public val messageKey: String? = null,
)

/** Decisions of policies (spec/rules.md section 11.2). A clause that cannot be evaluated fails closed. */
internal object Policies {
    /** A `forbid` clause. */
    class Forbid(val message: String?, val key: String?, val clause: () -> Boolean)

    /** Permits when some `permit` is true and no `forbid` is; the first `forbid` that is true explains. */
    fun decide(forbid: List<Forbid>, permit: List<() -> Boolean>): PolicyVerdict {
        val denied = forbid.firstOrNull { holds(it.clause, whenFailed = true) }
        return when {
            denied?.message != null -> PolicyVerdict(false, denied.message, denied.key)
            denied == null && permit.any { holds(it, whenFailed = false) } -> PolicyVerdict(true)
            else -> PolicyVerdict(false, "not permitted", "veld/not-permitted")
        }
    }

    /** What the conditions of `can<Endpoint>` say; one that cannot be evaluated says no. */
    fun allowed(condition: () -> Boolean): Boolean = holds(condition, whenFailed = false)

    private fun holds(clause: () -> Boolean, whenFailed: Boolean): Boolean = try {
        clause()
    } catch (_: RuleError) {
        whenFailed
    } catch (_: AbsentValue) {
        whenFailed
    }
}
