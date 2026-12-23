package dev.veld.runtime

/**
 * The wire form of a declared type, as data. Generated code builds one per declaration and [Wire]
 * reads it to validate, to apply defaults and to write canonical bytes.
 */
internal class Schema private constructor(
    val kind: Kind,
    val of: Schema? = null,
    val values: List<String> = emptyList(),
    val fields: List<Field> = emptyList(),
    val discriminator: String = "",
    val arms: List<Arm> = emptyList(),
    private val target: (() -> Schema)? = null,
    val bounds: Bounds = Bounds(),
    // #if rules
    val rules: ((RuleValue, RuleRun) -> Unit)? = null,
    val derive: ((RuleValue, RuleRun) -> Unit)? = null,
    // #endif
) {
    enum class Kind(val label: String) {
        STRING("string"), INT("int"), LONG("long"), FLOAT("float"), DECIMAL("decimal"), BOOL("bool"),
        DATE("date"), DATETIME("datetime"), TIME("time"), UUID("uuid"), BYTES("bytes"), JSON("json"),
        ENUM("enum"), LIST("list"), MAP("map"), PAGE("page"), OBJECT("object"), UNION("union"), REF("ref"),
    }

    /**
     * A member of an object. A [serverSet] member is read-only, a tenant or derived: a request may
     * lack it and never sends it. A [derived] one is computed, so it is not validated either.
     */
    class Field(
        val wire: String,
        val type: Schema,
        val optional: Boolean,
        val default: Json?,
        val serverSet: Boolean,
        val derived: Boolean,
    )

    /** An arm of a union; the schema is read on use because types may be recursive. */
    class Arm(val label: String, val schema: () -> Schema)

    /** The constraints of a value. */
    data class Bounds(
        val min: Double? = null,
        val max: Double? = null,
        val minLength: Int? = null,
        val maxLength: Int? = null,
        val pattern: String? = null,
        val format: String? = null,
    )

    /** The same schema with constraints. */
    fun limit(
        min: Double? = null,
        max: Double? = null,
        minLength: Int? = null,
        maxLength: Int? = null,
        pattern: String? = null,
        format: String? = null,
    ): Schema = Schema(
        kind, of, values, fields, discriminator, arms, target,
        Bounds(min, max, minLength, maxLength, pattern, format),
    )

    /** Follows references to a concrete schema. */
    fun resolve(): Schema {
        var at = this
        while (true) at = at.target?.invoke() ?: return at
    }

    /** The schema of the elements of a list, a map or a page. */
    fun element(): Schema = of ?: JSON

    /** The arm of a union value and its label, or `null` when the discriminator names none. */
    fun armOf(value: Json): Pair<String, Schema>? {
        val label = ((value as? Json.Obj)?.get(discriminator) as? Json.Str)?.value ?: return null
        val arm = arms.firstOrNull { it.label == label } ?: return null
        return label to arm.schema()
    }

    companion object {
        val STRING = Schema(Kind.STRING)
        val INT = Schema(Kind.INT)
        val LONG = Schema(Kind.LONG)
        val FLOAT = Schema(Kind.FLOAT)
        val DECIMAL = Schema(Kind.DECIMAL)
        val BOOL = Schema(Kind.BOOL)
        val DATE = Schema(Kind.DATE)
        val DATETIME = Schema(Kind.DATETIME)
        val TIME = Schema(Kind.TIME)
        val UUID = Schema(Kind.UUID)
        val BYTES = Schema(Kind.BYTES)
        val JSON = Schema(Kind.JSON)

        fun enumOf(values: List<String>) = Schema(Kind.ENUM, values = values)

        fun list(of: Schema) = Schema(Kind.LIST, of)

        fun map(of: Schema) = Schema(Kind.MAP, of)

        fun page(of: Schema) = Schema(Kind.PAGE, of)

        fun ref(target: () -> Schema) = Schema(Kind.REF, target = target)

        fun union(discriminator: String, vararg arms: Arm) =
            Schema(Kind.UNION, discriminator = discriminator, arms = arms.toList())

        // #if rules
        fun obj(
            vararg fields: Field,
            derive: ((RuleValue, RuleRun) -> Unit)? = null,
            rules: ((RuleValue, RuleRun) -> Unit)? = null,
        ) = Schema(Kind.OBJECT, fields = fields.toList(), rules = rules, derive = derive)
        // #endif
        // #if no_rules
        fun obj(vararg fields: Field) = Schema(Kind.OBJECT, fields = fields.toList())
        // #endif

        fun field(
            wire: String,
            type: Schema,
            optional: Boolean = false,
            default: Json? = null,
            serverSet: Boolean = false,
            derived: Boolean = false,
        ) = Field(wire, type, optional, default, serverSet, derived)

        fun arm(label: String, schema: () -> Schema) = Arm(label, schema)
    }
}
