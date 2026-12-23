package dev.veld.runtime

import java.math.BigDecimal
import java.time.Instant
import java.time.LocalDate
import java.time.LocalTime
import java.time.OffsetDateTime
import java.time.format.DateTimeFormatter
import java.util.UUID

/** Converts between Kotlin values and their wire form. */
public abstract class VeldCodec<T : Any> internal constructor() {
    /** Reads a value that [Wire] has checked; a malformed one is an [IllegalArgumentException]. */
    internal abstract fun read(json: Json): T

    internal abstract fun write(value: T): Json
}

/** A declared type: the companion of every generated model, enum and union. */
public abstract class VeldType<T : Any> internal constructor(
    /** The signature of the declaration (spec/ir.md section 5). */
    public val sig: String,
) : VeldCodec<T>() {
    internal abstract val schema: Schema

    /**
     * Reads a value from JSON text, for example one that [toJson] wrote. It may lack what only the
     * server sets. Throws [VeldTransportError] when the text is not such a value.
     */
    public fun fromJson(text: String): T {
        val json = try {
            Json.parse(text)
        } catch (e: JsonParseException) {
            throw VeldTransportError("the text is not valid JSON", e)
        }
        return Wire.decode(schema, json, ::read, local = true) { "the text does not match the contract" }
    }

    /** The canonical JSON text of [value]. */
    public fun toJson(value: T): String = write(value).canonical()

    /** What is wrong with the shape and the constraints of [value] as a request; empty when nothing is. */
    public fun validate(value: T): List<Issue> = Wire.validateRequest(schema, write(value), "$")
    // #if rules

    /**
     * The violated rules of [value] and of every value inside it, offline and with the messages the
     * server sends. [flags] answers the feature flags that guard a rule; without it a guarded rule
     * is not checked.
     */
    @JvmOverloads
    public fun check(value: T, flags: ((String) -> Boolean)? = null): List<Violation> =
        RuleWalk.check(schema, write(value), RuleMode.FULL, flags)

    /** Like [check] for a value about to be sent: rules that read what only the server sets are skipped. */
    @JvmOverloads
    public fun checkRequest(value: T, flags: ((String) -> Boolean)? = null): List<Violation> =
        RuleWalk.check(schema, write(value), RuleMode.REQUEST, flags)

    /**
     * Checks an unfinished value in wire form, for a form that is being filled in. Defaults are
     * applied; a rule that reads a required member that is missing is skipped, not failed.
     */
    public fun checkDraft(draft: Json.Obj): List<Violation> = RuleWalk.check(schema, draft, RuleMode.PARTIAL, null)

    /** [value] with its derived fields computed, as the server computes them. */
    public fun derive(value: T): T = read(RuleWalk.derive(schema, write(value), RuleMode.FULL, ArrayList()))
    // #endif
}

/** The codecs of the built-in types. */
internal object Codecs {
    private class Of<T : Any>(val reader: (Json) -> T, val writer: (T) -> Json) : VeldCodec<T>() {
        override fun read(json: Json): T = reader(json)

        override fun write(value: T): Json = writer(value)
    }

    private fun <T : Any> text(read: (String) -> T, write: (T) -> String): VeldCodec<T> =
        Of({ read(string(it)) }, { Json.Str(write(it)) })

    /** Refuses a value that is not a [what]. */
    fun refuse(what: String): Nothing = throw IllegalArgumentException("not a value of $what")

    private fun string(json: Json): String = (json as? Json.Str)?.value ?: refuse("string")

    private fun double(json: Json): Double = (json as? Json.Num)?.value ?: refuse("number")

    fun members(json: Json): Json.Obj = json as? Json.Obj ?: refuse("object")

    /** The discriminator [key] of a union value. */
    fun label(json: Json, key: String): String? = (members(json)[key] as? Json.Str)?.value

    /** The wire form of an arm of a union, with its discriminator. */
    fun labelled(arm: Json, key: String, label: String): Json = Json.Obj(members(arm).members + (key to Json.Str(label)))

    val string: VeldCodec<String> = text({ it }, { it })
    val int: VeldCodec<Int> = Of({ double(it).toInt() }, { Json.of(it) })
    val long: VeldCodec<Long> = text(String::toLong, Long::toString)
    val float: VeldCodec<Double> = Of(::double) { Json.of(it) }
    val bool: VeldCodec<Boolean> =
        Of({ (it as? Json.Bool)?.value ?: refuse("bool") }, { Json.of(it) })
    val decimal: VeldCodec<BigDecimal> = text(::BigDecimal, BigDecimal::toPlainString)
    val date: VeldCodec<LocalDate> = text(LocalDate::parse, LocalDate::toString)
    val time: VeldCodec<LocalTime> = text({ LocalTime.parse(Texts.nanos(it)) }, DateTimeFormatter.ISO_LOCAL_TIME::format)
    val datetime: VeldCodec<Instant> = text(Texts::instant, Texts::instantText)
    val uuid: VeldCodec<UUID> = text(UUID::fromString, UUID::toString)
    val bytes: VeldCodec<VeldBytes> = text(VeldBytes::fromBase64, VeldBytes::toBase64)
    val json: VeldCodec<Json> = Of({ it }, { it })

    fun <T : Any> list(item: VeldCodec<T>): VeldCodec<List<T>> = Of(
        { json -> (json as? Json.Arr)?.items?.map(item::read) ?: refuse("list") },
        { value -> Json.Arr(value.map(item::write)) },
    )

    fun <T : Any> map(value: VeldCodec<T>): VeldCodec<Map<String, T>> = Of(
        { json -> members(json).members.mapValues { value.read(it.value) } },
        { map -> Json.Obj(map.mapValues { value.write(it.value) }) },
    )

    fun <T : Any> page(item: VeldCodec<T>): VeldCodec<Page<T>> = Of(
        { json ->
            val o = members(json)
            Page(o.req("items", list(item)), o.req("total", long), o.req("page", int), o.req("size", int))
        },
        { page ->
            Json.obj(
                "items" to list(item).write(page.items),
                "total" to long.write(page.total),
                "page" to int.write(page.page),
                "size" to int.write(page.size),
            )
        },
    )
}

/** The texts of dates and times. */
internal object Texts {
    private val FRACTION = Regex("(\\.\\d{9})\\d+")
    private val TRAILING = Regex("(\\.\\d*?)0+Z$")

    /** At most nine digits of a fraction, the precision of `java.time`. */
    fun nanos(text: String): String = FRACTION.replace(text, "$1")

    fun instant(text: String): Instant = OffsetDateTime.parse(nanos(text)).toInstant()

    /** UTC with `Z`, no zeros at the end of the fraction (spec/ir.md section 5.3). */
    fun instantText(at: Instant): String =
        TRAILING.replace(DateTimeFormatter.ISO_INSTANT.format(at), "$1Z").replace(".Z", "Z")
}
