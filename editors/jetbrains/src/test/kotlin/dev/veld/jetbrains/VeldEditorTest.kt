package dev.veld.jetbrains

import com.intellij.codeInsight.completion.CompletionType
import com.intellij.codeInsight.navigation.actions.GotoDeclarationAction
import com.intellij.lang.annotation.HighlightSeverity
import com.intellij.openapi.command.WriteCommandAction
import com.intellij.psi.codeStyle.CodeStyleManager
import com.redhat.devtools.lsp4ij.LanguageServiceAccessor
import com.redhat.devtools.lsp4ij.ServerStatus
import com.redhat.devtools.lsp4ij.features.rename.LSPRenameUnitTestMode
import com.redhat.devtools.lsp4ij.features.rename.LSPRenameUnitTestMode.LSPRenameUnitTestModeHandler
import org.eclipse.lsp4j.RenameParams
import org.junit.Test
import java.io.File

/**
 * What a user does in the editor, through LSP4IJ and the program that VELD_BIN names. The same
 * contract and expectations as `editors/vscode/test/host/suite.js`.
 */
class VeldEditorTest : VeldProjectTestCase() {
    @Test
    fun `the server starts when the user trusts the project`() {
        trust(false)
        open("shop.veld")
        waitUntil("the server was not refused") { refusals().any { VeldTrust.PROBLEM in it.message.orEmpty() } }
        trust(true)
        waitUntil("the server did not start") { status() == ServerStatus.started }
    }

    @Test
    fun `the server follows a changed path, with and without an open file`() {
        VeldLanguageServerFactory.restart(fixture.project)
        open("shop.veld")
        waitUntil("the server did not start") { status() == ServerStatus.started }
        VeldSettings.getInstance().executablePath = File(root, "missing").path
        VeldLanguageServerFactory.restart(fixture.project)
        waitUntil("the wrong path was not used") { refusals().any { "does not exist" in it.message.orEmpty() } }
        VeldSettings.getInstance().executablePath = program
        VeldLanguageServerFactory.restart(fixture.project)
        waitUntil("the server is not back") { status() == ServerStatus.started }
    }

    @Test
    fun `an error is shown, fixed by its quick fix, and cleared`() {
        val shop = open("shop.veld")
        waitUntil("the server did not start") { status() == ServerStatus.started }
        replace(shop, "-> Item", "-> Itm")
        waitUntil("no error is shown") { errors().any { it.contains("Itm") } }

        moveTo("Itm")
        waitUntil("no quick fix") { fixes().isNotEmpty() }
        fixture.launchAction(fixes().first())
        assertTrue(shop.text, shop.text.contains("-> Item |"))
        waitUntil("the error stays") { errors().isEmpty() }
    }

    @Test
    fun `definition and usages cross files`() {
        open("shop.veld")
        moveTo("Item |")
        waitUntil("no definition") { definitionFile() == "items.veld" }

        open("items.veld")
        moveTo("Item {")
        // A set: LSP4IJ also asks for the definition, and lists it once more.
        val uses = setOf("model Item {", "use items.{Item}", "get \"/{id}\" getItem(id: uuid) -> Item | NotFound")
        waitUntil("not the three uses") { usages() == uses }
    }

    @Test
    fun `rename reaches rules and other files`() {
        val shop = open("shop.veld")
        val items = open("items.veld")
        waitUntil("the server did not start") { status() == ServerStatus.started }

        rename("price", "cost")
        waitUntil(items.text) { items.text.contains("cost: decimal") && items.text.contains("rule positive: cost > 0") }
        rename("Item {", "Product")
        waitUntil(shop.text) { shop.text.contains("use items.{Product}") && shop.text.contains("-> Product |") }
        assertTrue(items.text, items.text.contains("model Product"))
        waitUntil("the renamed contract has errors") { errors().isEmpty() }
    }

    @Test
    fun `completion and formatting work`() {
        val items = open("items.veld")
        moveTo("decimal")
        waitUntil("no completion") {
            fixture.complete(CompletionType.BASIC)
            fixture.lookupElementStrings.orEmpty().containsAll(listOf("decimal", "uuid"))
        }

        replace(items, "  id: uuid", "  id:uuid")
        waitUntil(items.text) {
            WriteCommandAction.runWriteCommandAction(fixture.project) {
                CodeStyleManager.getInstance(fixture.project).reformat(fixture.file)
            }
            items.text.contains("  id: uuid")
        }
    }

    private fun moveTo(text: String) {
        val offset = fixture.editor.document.text.indexOf(text)
        assertTrue(text, offset >= 0)
        fixture.editor.caretModel.moveToOffset(offset)
    }

    /** Why the server is not running: its last error with the causes. */
    private fun refusals(): Sequence<Throwable> {
        val servers = LanguageServiceAccessor.getInstance(fixture.project).startedServers
        return servers.asSequence().flatMap { server -> generateSequence<Throwable>(server.serverError) { it.cause } }
    }

    private fun errors() = fixture.doHighlighting(HighlightSeverity.ERROR).map { it.description.orEmpty() }

    private fun fixes() = fixture.availableIntentions.filter { it.text.contains("Item") }

    private fun usages() = fixture.testFindUsagesUsingAction().map { it.presentation.plainText.trim() }.toSet()

    private fun definitionFile() = GotoDeclarationAction.findTargetElement(fixture.project, fixture.editor, fixture.caretOffset)?.containingFile?.name

    /** Renames what is at `at`, as Shift+F6 does; the handler stands for the dialog. */
    private fun rename(at: String, newName: String) {
        moveTo(at)
        var refused: String? = null
        LSPRenameUnitTestMode.set(object : LSPRenameUnitTestModeHandler {
            override fun showErrorHint(message: String) { refused = message }
            override fun showRenameRefactoringDialog(params: RenameParams) { params.newName = newName }
        })
        try {
            fixture.performEditorAction("RenameElement")
        } finally {
            LSPRenameUnitTestMode.set(null)
        }
        assertNull(refused)
    }
}
