package dev.veld.jetbrains

import com.intellij.execution.process.BaseProcessHandler
import com.intellij.execution.process.ProcessEvent
import com.intellij.execution.process.ProcessListener
import com.intellij.execution.ui.RunContentDescriptor
import com.intellij.execution.ui.RunContentManager
import com.intellij.openapi.util.Disposer
import com.intellij.openapi.util.Key
import com.intellij.openapi.util.SystemInfo
import com.intellij.openapi.vfs.LocalFileSystem
import com.intellij.testFramework.replaceService
import org.junit.Test
import java.io.File
import java.lang.reflect.Proxy
import java.util.concurrent.CopyOnWriteArrayList

/** The actions under Tools | Veld, run as the menu runs them, with the program that VELD_BIN names. */
class VeldCommandsTest : VeldProjectTestCase() {
    /** What the actions showed in the Run tool window. */
    private val shown = CopyOnWriteArrayList<Run>()

    private val generated get() = File(root, "src/generated/index.ts")

    override fun setUp() {
        super.setUp()
        File(root, "veld.toml").writeText(CONFIG)
        // The Run tool window has no content in a test. This one stands in for it.
        val type = RunContentManager::class.java
        val window = Proxy.newProxyInstance(type.classLoader, arrayOf(type)) { _, method, args ->
            if (method.name == "showRunContent") {
                val content = args.firstNotNullOf { it as? RunContentDescriptor }
                Disposer.register(fixture.testRootDisposable, content)
                shown += Run(content)
            }
            if (method.name == "getAllDescriptors") emptyList<RunContentDescriptor>() else null
        } as RunContentManager
        fixture.project.replaceService(type, window, fixture.testRootDisposable)
    }

    @Test
    fun `from an edit to generated code that is up to date`() {
        val shop = open("shop.veld")
        run(VeldCommands.VALIDATE).expect(0, "1 service, 1 endpoint")
        run(VeldCommands.GENERATE_CHECK).expect(1, "out of date")
        run(VeldCommands.GENERATE_DRY_RUN).expect(0, "would create")
        assertFalse("a dry run wrote files", generated.exists())

        run(VeldCommands.GENERATE).expect(0, "created")
        assertTrue(generated.isFile)
        waitUntil("the IDE does not see the new files") { inTheIde(generated) }
        run(VeldCommands.GENERATE_CHECK).expect(0, "up to date")

        // The command reads the disk, so what was typed has to be there before it runs.
        replace(open("items.veld"), "price: decimal", "price: decimal\n  note?: string")
        run(VeldCommands.GENERATE_CHECK).expect(1, "out of date")
        run(VeldCommands.GENERATE).expect(0, "updated")
        run(VeldCommands.GENERATE_CHECK).expect(0, "up to date")
        replace(shop, "-> Item", "-> Itm")
        run(VeldCommands.VALIDATE).expect(1, "Itm")
    }

    @Test
    fun `a generated file that was edited is not overwritten`() {
        open("shop.veld")
        run(VeldCommands.GENERATE).expect(0, "created")
        generated.appendText("// mine\n")
        val edited = generated.readText()
        run(VeldCommands.GENERATE_CHECK).expect(1, "index.ts")
        run(VeldCommands.GENERATE).expect(1, "nothing was written")
        assertEquals(edited, generated.readText())
    }

    @Test
    fun `the stop button ends a command with the processes it started`() {
        // One that does not listen to Ctrl+C.
        val wait = if (SystemInfo.isWindows) "ping -n 120 127.0.0.1" else "trap '' INT && sleep 120"
        File(root, "veld.toml").appendText("\n[hooks]\npost-generate = \"echo waiting && $wait\"\n")
        open("shop.veld")
        for (command in listOf(VeldCommands.GENERATE, VeldCommands.WATCH)) {
            val run = start(command)
            waitUntil("${command.title} did not start: ${run.text}") { "waiting" in run.text }
            val processes = run.processes()
            assertTrue("the hook does not run: ${run.text}", processes.size > 1)
            run.handler.destroyProcess()
            waitUntil("${command.title} did not stop") { run.handler.isProcessTerminated }
            waitUntil("${command.title} left a process") { processes.none { it.isAlive } }
        }
    }

    private fun start(command: VeldCommand): Run {
        val before = shown.size
        fixture.performEditorAction(command.actionId)
        waitUntil("${command.title} was not run") { shown.size > before }
        return shown.last()
    }

    private fun run(command: VeldCommand): Run {
        val run = start(command)
        waitUntil("${command.title} did not end: ${run.text}") { run.handler.isProcessTerminated }
        return run
    }

    /** Whether the IDE knows the file without looking at the disk again. */
    private fun inTheIde(file: File) = LocalFileSystem.getInstance().findFileByPathIfCached(file.path) != null

    /** One command with its output. */
    private class Run(content: RunContentDescriptor) : ProcessListener {
        val handler = content.processHandler as BaseProcessHandler<*>
        private val output = StringBuffer()
        val text get() = output.toString()

        init {
            handler.addProcessListener(this)
        }

        override fun onTextAvailable(event: ProcessEvent, outputType: Key<*>) {
            output.append(event.text)
        }

        fun processes(): List<ProcessHandle> {
            val process = handler.process.toHandle()
            return listOf(process) + process.descendants().toList()
        }

        fun expect(exitCode: Int, part: String) {
            assertEquals(text, exitCode, handler.exitCode)
            assertTrue(text, part in text)
        }
    }

    private companion object {
        val CONFIG = """
            [service]
            name = "shop"

            [server]
            emitter = "node"
        """.trimIndent() + "\n"
    }
}
