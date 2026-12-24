package dev.veld.jetbrains

import com.intellij.codeInsight.completion.CompletionType
import com.intellij.codeInsight.navigation.actions.GotoDeclarationAction
import com.intellij.ide.impl.setTrusted
import com.intellij.lang.annotation.HighlightSeverity
import com.intellij.openapi.application.PathManager
import com.intellij.openapi.command.WriteCommandAction
import com.intellij.openapi.editor.Document
import com.intellij.openapi.fileEditor.FileDocumentManager
import com.intellij.openapi.vfs.LocalFileSystem
import com.intellij.openapi.vfs.newvfs.impl.VfsRootAccess
import com.intellij.psi.codeStyle.CodeStyleManager
import com.intellij.testFramework.PlatformTestUtil
import com.intellij.testFramework.UsefulTestCase
import com.intellij.testFramework.builders.EmptyModuleFixtureBuilder
import com.intellij.testFramework.fixtures.CodeInsightTestFixture
import com.intellij.testFramework.fixtures.IdeaTestFixtureFactory
import com.redhat.devtools.lsp4ij.LanguageServerManager
import com.redhat.devtools.lsp4ij.LanguageServiceAccessor
import com.redhat.devtools.lsp4ij.ServerStatus
import com.redhat.devtools.lsp4ij.features.rename.LSPRenameUnitTestMode
import com.redhat.devtools.lsp4ij.features.rename.LSPRenameUnitTestMode.LSPRenameUnitTestModeHandler
import org.eclipse.lsp4j.RenameParams
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.junit.runners.JUnit4
import java.io.File
import java.nio.file.Files

/**
 * What a user does in the editor, through LSP4IJ and the program that VELD_BIN names. The same
 * contract and expectations as `editors/vscode/test/host/suite.js`.
 *
 * JUnit 4, so that a run without that program says skipped and not passed.
 */
@RunWith(JUnit4::class)
class VeldEditorTest : UsefulTestCase() {
    private lateinit var root: File
    private lateinit var fixture: CodeInsightTestFixture

    private val program = System.getenv("VELD_BIN").orEmpty()

    override fun setUp() {
        super.setUp()
        // On the disk, because the server reads the project from there. The fixture opens the folder
        // `<path>/<name>`, and replaces characters such as `&` in the name.
        root = File(Files.createTempDirectory("veld").toRealPath().toFile(), "Café project")
        val contracts = File(root, "contracts").apply { mkdirs() }
        File(root, "veld.toml").writeText("[service]\nname = \"shop\"\n")
        File(contracts, "items.veld").writeText(ITEMS)
        File(contracts, "shop.veld").writeText(SHOP)

        val factory = IdeaTestFixtureFactory.getFixtureFactory()
        val project = factory.createFixtureBuilder(root.name, root.parentFile.toPath(), true)
        project.addModule(EmptyModuleFixtureBuilder::class.java).addContentRoot(root.path)
        fixture = factory.createCodeInsightFixture(project.fixture)
        fixture.setUp()
        VfsRootAccess.allowRootAccess(testRootDisposable, PathManager.getPluginsPath()) // LSP4IJ reads its own JAR.
        VeldSettings.getInstance().executablePath = program
        trust(true)
    }

    @Before
    fun needsVeld() = assumeTrue("VELD_BIN is not set", program.isNotEmpty())

    override fun tearDown() {
        try {
            val servers = LanguageServerManager.getInstance(fixture.project)
            // `stop` alone also disables the server, for the next test too.
            servers.stop(VeldLanguageServerFactory.SERVER_ID, LanguageServerManager.StopOptions().setWillDisable(false))
            waitUntil("the server did not stop") { servers.getServerStatus(VeldLanguageServerFactory.SERVER_ID) != ServerStatus.started }
            VeldSettings.getInstance().executablePath = ""
            fixture.tearDown()
            root.parentFile.deleteRecursively()
        } catch (e: Throwable) {
            addSuppressedException(e)
        } finally {
            super.tearDown()
        }
    }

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

    private fun open(name: String): Document {
        val file = LocalFileSystem.getInstance().refreshAndFindFileByIoFile(File(root, "contracts/$name"))!!
        fixture.openFileInEditor(file)
        return FileDocumentManager.getInstance().getDocument(file)!!
    }

    private fun moveTo(text: String) {
        val offset = fixture.editor.document.text.indexOf(text)
        assertTrue(text, offset >= 0)
        fixture.editor.caretModel.moveToOffset(offset)
    }

    private fun replace(document: Document, old: String, new: String) = WriteCommandAction.runWriteCommandAction(fixture.project) {
        document.setText(document.text.replaceFirst(old, new))
    }

    @Suppress("DEPRECATION")
    private fun trust(given: Boolean) = fixture.project.setTrusted(given)

    private fun status() = LanguageServerManager.getInstance(fixture.project).getServerStatus(VeldLanguageServerFactory.SERVER_ID)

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

    private fun waitUntil(message: String, condition: () -> Boolean) = PlatformTestUtil.waitWithEventsDispatching(message, condition, 30)

    private companion object {
        val ITEMS = """
            /// Something for sale.
            model Item {
              id: uuid
              price: decimal

              rule positive: price > 0
            }
        """.trimIndent() + "\n"
        val SHOP = """
            use items.{Item}

            /// The public shop.
            @auth(none)
            service Shop at "/items" {
              /// One item.
              get "/{id}" getItem(id: uuid) -> Item | NotFound
            }
        """.trimIndent() + "\n"
    }
}
