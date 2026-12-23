package veldtest

import gen.ca.runtime.Json
import java.io.File

/** A violation, whichever generated client found it. */
class Found(val rule: String, val path: String, val fields: List<String>, val message: String, val error: String?)

/** The checks of a generated type. */
class Subject(
    val check: (text: String, request: Boolean, flags: ((String) -> Boolean)?) -> List<Found>,
    val draft: (text: String) -> List<Found>,
    val derive: (text: String) -> String,
)

/**
 * Runs the vectors of `tests/rules/core` through generated code: `<group> <cases>`. Prints a line of
 * JSON for each case, which the Rust test compares with what the vector expects.
 */
object Vectors {
    private val groups = mapOf(
        "core" to veldtest.v_core.subjects,
        "derived" to veldtest.v_derived.subjects,
        "flags" to veldtest.v_flags.subjects,
        "rollout" to veldtest.v_rollout.subjects,
        "rollout_off" to veldtest.v_rollout_off.subjects,
    )

    @JvmStatic
    fun main(args: Array<String>) {
        val subjects = groups.getValue(args[0])
        File(args[1]).forEachLine { println(answer(subjects, Json.parse(it) as Json.Obj)) }
    }

    private fun answer(subjects: Map<String, Subject>, case: Json.Obj): String {
        val out = LinkedHashMap<String, Json>()
        try {
            val subject = subjects.getValue((case["type"] as Json.Str).value)
            val value = checkNotNull(case["value"]).canonical()
            val on = (case["flags"] as Json.Arr).items.map { (it as Json.Str).value }
            val flags = if (case["provider"] is Json.Str) { _: String -> error("the provider failed") } else { name: String -> name in on }
            val found = when {
                case["partial"] == Json.of(true) -> subject.draft(value)
                else -> subject.check(value, case["request"] == Json.of(true), flags)
            }
            out["violations"] = Json.array(found.map(::violation))
            if (case["derive"] == Json.of(true)) out["derived"] = Json.parse(subject.derive(value))
        } catch (e: RuntimeException) {
            out["failed"] = Json.of(e.toString())
        }
        return Json.obj(*out.toList().toTypedArray()).canonical()
    }

    private fun violation(v: Found): Json {
        val members = arrayListOf<Pair<String, Json?>>(
            "rule" to Json.of(v.rule),
            "path" to Json.of(v.path),
            "fields" to Json.array(v.fields.map { Json.of(it) }),
            "message" to Json.of(v.message),
        )
        if (v.error != null) members.add("error" to Json.of(v.error))
        return Json.obj(*members.toTypedArray())
    }
}
