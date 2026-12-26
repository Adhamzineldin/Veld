package dev.veld.jetbrains

import com.intellij.ide.impl.setTrusted
import com.intellij.openapi.application.PathManager
import com.intellij.openapi.command.WriteCommandAction
import com.intellij.openapi.editor.Document
import com.intellij.openapi.fileEditor.FileDocumentManager
import com.intellij.openapi.vfs.LocalFileSystem
import com.intellij.openapi.vfs.newvfs.impl.VfsRootAccess
import com.intellij.testFramework.PlatformTestUtil
import com.intellij.testFramework.UsefulTestCase
import com.intellij.testFramework.builders.EmptyModuleFixtureBuilder
import com.intellij.testFramework.fixtures.CodeInsightTestFixture
import com.intellij.testFramework.fixtures.IdeaTestFixtureFactory
import com.redhat.devtools.lsp4ij.LanguageServerManager
import com.redhat.devtools.lsp4ij.ServerStatus
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.runner.RunWith
import org.junit.runners.JUnit4
import java.io.File
import java.nio.file.Files

/**
 * A project of one service on the disk, open in the IDE, with the program that VELD_BIN names.
 *
 * JUnit 4, so that a run without that program says skipped and not passed.
 */
@RunWith(JUnit4::class)
abstract class VeldProjectTestCase : UsefulTestCase() {
    protected lateinit var root: File
    protected lateinit var fixture: CodeInsightTestFixture

    protected val program = System.getenv("VELD_BIN").orEmpty()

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

    protected fun open(name: String): Document {
        val file = LocalFileSystem.getInstance().refreshAndFindFileByIoFile(File(root, "contracts/$name"))!!
        fixture.openFileInEditor(file)
        return FileDocumentManager.getInstance().getDocument(file)!!
    }

    protected fun replace(document: Document, old: String, new: String) = WriteCommandAction.runWriteCommandAction(fixture.project) {
        document.setText(document.text.replaceFirst(old, new))
    }

    @Suppress("DEPRECATION")
    protected fun trust(given: Boolean) = fixture.project.setTrusted(given)

    protected fun status() = LanguageServerManager.getInstance(fixture.project).getServerStatus(VeldLanguageServerFactory.SERVER_ID)

    protected fun waitUntil(message: String, condition: () -> Boolean) = PlatformTestUtil.waitWithEventsDispatching(message, condition, 30)

    protected companion object {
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
