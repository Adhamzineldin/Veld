package dev.veld.jetbrains

import com.intellij.execution.process.CapturingProcessHandler
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File
import java.io.InputStream

/** Starts the real program that the environment variable VELD_BIN names. CI sets it. */
class VeldProcessTest {
    @get:Rule
    val tmp = TemporaryFolder()

    private lateinit var exe: String

    @Before
    fun copyIntoAnAwkwardDirectory() {
        val bin = System.getenv("VELD_BIN").orEmpty()
        assumeTrue("VELD_BIN is not set", bin.isNotEmpty())
        val target = File(tmp.newFolder("Café & Co (1)"), File(bin).name)
        exe = File(bin).copyTo(target).apply { setExecutable(true) }.path
    }

    @Test
    fun `the connection speaks the language server protocol and ends`() {
        val server = VeldConnectionProvider(null, exe)
        server.start()
        try {
            send(server, """{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"processId":null,"rootUri":null,"capabilities":{}}}""")
            val answer = receive(server.inputStream!!)
            assertTrue(answer, answer.contains("\"serverInfo\"") && answer.contains("\"renameProvider\""))
        } finally {
            server.stop()
        }
    }

    @Test
    fun `a command runs in its directory with its arguments unchanged`() {
        val project = tmp.newFolder("shop é & co")
        File(project, "contracts").mkdir()
        File(project, "veld.toml").writeText("[service]\nname = \"shop\"\n")
        File(project, "contracts/a.veld").writeText("/// A thing.\nmodel Thing {\n  id: uuid\n}\n")
        val target = File(project, "a & b %PATH% ^!.json")
        val command = VeldRunner.commandLine(exe, VeldCommands.exportOpenApi(target.path), project)
        val output = CapturingProcessHandler(command).runProcess(60_000)
        assertEquals(output.stdout + output.stderr, 0, output.exitCode)
        assertTrue(target.readText().contains("openapi"))
    }

    private fun send(server: VeldConnectionProvider, body: String) {
        val out = server.outputStream!!
        out.write("Content-Length: ${body.toByteArray().size}\r\n\r\n$body".toByteArray())
        out.flush()
    }

    private fun receive(input: InputStream): String {
        val header = StringBuilder()
        while (!header.endsWith("\r\n\r\n")) header.append(input.read().also { check(it >= 0) { "the server ended" } }.toChar())
        val length = Regex("Content-Length: (\\d+)").find(header)!!.groupValues[1].toInt()
        return String(input.readNBytes(length))
    }
}
