package dev.veld.jetbrains

import com.intellij.openapi.editor.DefaultLanguageHighlighterColors
import com.intellij.openapi.editor.colors.TextAttributesKey
import com.intellij.openapi.editor.ex.EditorEx
import com.intellij.testFramework.PlatformTestUtil
import com.intellij.testFramework.fixtures.BasePlatformTestCase

/** The colours that the editor shows before, or without, the language server. */
class VeldHighlightingTest : BasePlatformTestCase() {
    fun testTheGrammarColoursTheEditor() {
        myFixture.configureByText("shop.veld", CONTRACT)
        // The IDE loads TextMate grammars in the background.
        PlatformTestUtil.waitWithEventsDispatching("`model` has no colour", { keysAt("model").isNotEmpty() }, 30)

        assertColour("/// An order", DefaultLanguageHighlighterColors.LINE_COMMENT)
        assertColour("model", DefaultLanguageHighlighterColors.KEYWORD)
        assertColour("/orders", DefaultLanguageHighlighterColors.STRING)
        assertColour("carries", DefaultLanguageHighlighterColors.KEYWORD)
    }

    private fun assertColour(text: String, expected: TextAttributesKey) {
        val keys = keysAt(text)
        assertTrue("`$text` has $keys", keys.any { it == expected || it.fallbackAttributeKey == expected })
    }

    private fun keysAt(text: String): List<TextAttributesKey> {
        val highlighter = (myFixture.editor as EditorEx).highlighter
        return highlighter.createIterator(CONTRACT.indexOf(text)).textAttributesKeys.toList()
    }

    private companion object {
        val CONTRACT = """
            /// An order.
            model Order { id: uuid }

            event Paid { id: uuid }
            channel Orders { carries Paid }

            service Orders at "/orders" {
              get "/{id}" one(id: uuid) -> Order
            }
        """.trimIndent()
    }
}
