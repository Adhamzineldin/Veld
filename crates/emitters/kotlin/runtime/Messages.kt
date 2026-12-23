package dev.veld.runtime

/** A text and the language it is in; [language] is `null` for the text of the contract itself. */
public data class LocalizedText(
    public val text: String,
    public val language: String?,
)

/**
 * The message catalogs of a contract (spec/platform.md section 22): the text of each message key by
 * language, and the choice of a language as the server makes it.
 */
public class MessageCatalogs internal constructor(
    /** Language tag in lower case, then message key, then text. */
    public val messages: Map<String, Map<String, String>>,
    /** The message key of each rule id. */
    public val keys: Map<String, String>,
) {
    /** The languages there is a catalog for. */
    public val languages: Set<String> get() = messages.keys

    /** The text of [violation] for a reader who accepts [languages], written like an `Accept-Language` header. */
    public fun textOf(violation: Violation, languages: String?): LocalizedText {
        val key = violation.messageKey ?: keys[violation.rule]
        // The text of a rule that could not be evaluated is not the author's, so no catalog has it.
        if (key == null || violation.error != null) return LocalizedText(violation.message, null)
        return text(chooseLanguage(languages, this.languages), key, violation.message)
    }

    /** The text of [key] in the catalog of [language], or [fallback]. */
    public fun text(language: String?, key: String, fallback: String): LocalizedText {
        val found = messages[language ?: ""]?.get(key) ?: return LocalizedText(fallback, null)
        return LocalizedText(found, language)
    }

    public companion object {
        private val RANGE = Regex("[a-z]{1,8}(?:-[a-z0-9]{1,8})*")
        private val QUALITY = Regex("[+-]?(?:[0-9]+\\.?[0-9]*|\\.[0-9]+)(?:[eE][+-]?[0-9]+)?")
        private const val SPACES = "\u0085\u00a0\u1680\u2028\u2029\u202f\u205f\u3000"

        /**
         * The first language of [header], in its order of preference, that is in [available]. `pt-br`
         * takes `pt-br` and then `pt`; `pt` does not take `pt-br`. `null` when nothing fits.
         */
        @JvmStatic
        public fun chooseLanguage(header: String?, available: Collection<String>): String? =
            header?.let(::accepted).orEmpty().firstNotNullOfOrNull { tag ->
                listOf(tag, tag.substringBefore('-')).firstOrNull { it in available }
            }

        /** The tags of an `Accept-Language` value, best first. */
        private fun accepted(header: String): List<String> = header.split(',')
            .map { entry ->
                val parts = entry.split(';')
                lower(trim(parts[0])) to quality(parts.drop(1))
            }
            .filter { (tag, quality) -> quality > 0.0 && RANGE.matches(tag) }
            .sortedByDescending { it.second }
            .map { it.first }

        /** The `q` of an entry; zero, which drops the entry, when it is not a number from 0 to 1. */
        private fun quality(parameters: List<String>): Double {
            val q = parameters.map(::trim).firstOrNull { '=' in it && lower(trim(it.substringBefore('='))) == "q" } ?: return 1.0
            val text = trim(q.substringAfter('='))
            val value = if (QUALITY.matches(text)) text.toDouble() else return 0.0
            return if (value in 0.0..1.0) value else 0.0
        }

        /** ASCII letters only, whatever the locale of the device. */
        private fun lower(text: String): String = text.map { if (it in 'A'..'Z') it + 32 else it }.joinToString("")

        private fun trim(text: String): String =
            text.trim { it in '\t'..'\r' || it == ' ' || it in '\u2000'..'\u200a' || it in SPACES }
    }
}
