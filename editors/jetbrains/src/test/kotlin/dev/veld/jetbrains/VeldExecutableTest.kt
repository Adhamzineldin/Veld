package dev.veld.jetbrains

import dev.veld.jetbrains.VeldExecutable.Found
import dev.veld.jetbrains.VeldExecutable.Missing
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** The cases of editors/vscode/test/launch.test.js. The files are a map, so every layout is tested everywhere. */
class VeldExecutableTest {
    private class Fake(
        override val windows: Boolean,
        override val npmTarget: String?,
        private val files: Map<String, String>,
        override val path: String = "",
        private val links: Map<String, String> = emptyMap(),
    ) : VeldExecutable.Host {
        override val home = if (windows) "C:\\Users\\Ann" else "/home/ann"
        override fun isFile(file: String) = file in files || file in links
        override fun read(file: String) = files[file]
        override fun real(file: String) = links[file] ?: file
    }

    private fun windows(files: Map<String, String>, path: String = "") = Fake(true, "x86_64-pc-windows-msvc", files, path)

    private val npm = "C:\\Users\\Ann\\AppData\\Roaming\\npm"
    private val pkg = "$npm\\node_modules\\@maayn\\veld"
    private val native = "$pkg\\binaries\\x86_64-pc-windows-msvc\\veld.exe"
    private fun shim(target: String) = "@ECHO off\r\nSETLOCAL\r\n\"%_prog%\"  \"%dp0%\\$target\" %*\r\n"
    private val globalInstall = mapOf(
        "$npm\\veld" to "#!/bin/sh",
        "$npm\\veld.cmd" to shim("node_modules\\@maayn\\veld\\bin\\veld.js"),
        native to "",
    )

    private fun problem(result: VeldExecutable.Result) = (result as Missing).problem

    @Test
    fun `an npm installation on Windows resolves to its native program`() {
        val host = windows(globalInstall, "C:\\Windows;$npm")
        for (setting in listOf("", "  ", "veld", "$npm\\veld.cmd", "$npm\\veld", "\"$npm\\veld.cmd\"")) {
            assertEquals(setting, Found(native), VeldExecutable.find(setting, null, host))
        }
    }

    @Test
    fun `a local npm or pnpm installation is found from the project`() {
        val app = "D:\\Work Projects\\Café & Co"
        val exe = "$app\\node_modules\\@maayn\\veld\\binaries\\x86_64-pc-windows-msvc\\veld.exe"
        for (line in listOf(shim("..\\@maayn\\veld\\bin\\veld.js"), "\"%~dp0\\..\\@maayn\\veld\\bin\\veld.js\" %*")) {
            val host = windows(mapOf("$app\\node_modules\\.bin\\veld.cmd" to line, exe to ""))
            // The IDE writes the project directory with forward slashes.
            assertEquals(Found(exe), VeldExecutable.find("./node_modules/.bin/veld", app.replace('\\', '/'), host))
        }
    }

    @Test
    fun `PATH is searched in order and never in the project`() {
        val files = globalInstall + mapOf("C:\\tools\\veld.exe" to "", "C:\\repo\\veld.exe" to "", ".\\veld.exe" to "", "veld.exe" to "")
        fun found(path: String) = VeldExecutable.find("veld", "C:\\repo", windows(files, path))
        assertEquals(Found("C:\\tools\\veld.exe"), found("\"C:\\tools\";$npm"))
        assertEquals(Found(native), found("$npm;C:\\tools"))
        assertTrue(problem(found(".;;C:\\Windows")).contains("not found on PATH"))
        val unix = Fake(false, null, mapOf("/repo/veld" to "", "./veld" to ""), ".::/usr/bin")
        assertTrue(problem(VeldExecutable.find("veld", "/repo", unix)).contains("not found on PATH"))
    }

    @Test
    fun `a path is used as it is written`() {
        for (exe in listOf("C:\\Program Files\\Veld Édition\\veld.exe", "C:\\a & b\\100%\\c!^\\veld.exe", "\\\\server\\share\\veld.exe")) {
            assertEquals(Found(exe), VeldExecutable.find(" $exe ", null, windows(mapOf(exe to ""))))
        }
        val unix = Fake(false, null, mapOf("/home/ann/bin/veld" to "", "/repo/tools/veld" to ""))
        assertEquals(Found("/home/ann/bin/veld"), VeldExecutable.find("~/bin/veld", null, unix))
        assertEquals(Found("/repo/tools/veld"), VeldExecutable.find("tools/veld", "/repo", unix))
        assertTrue(problem(VeldExecutable.find("tools/veld", null, unix)).contains("does not exist"))
    }

    @Test
    fun `an npm link on macOS resolves to the native program and other links stay`() {
        val root = "/usr/local/lib/node_modules/@maayn/veld"
        val exe = "$root/binaries/aarch64-apple-darwin/veld"
        val links = mapOf("/usr/local/bin/veld" to "$root/bin/veld.js", "/opt/homebrew/bin/veld" to "/opt/homebrew/Cellar/veld/2/bin/veld")
        fun at(path: String) = VeldExecutable.find("", null, Fake(false, "aarch64-apple-darwin", mapOf(exe to ""), path, links))
        assertEquals(Found(exe), at("/usr/bin:/usr/local/bin"))
        assertEquals(Found("/opt/homebrew/bin/veld"), at("/opt/homebrew/bin"))
    }

    @Test
    fun `what cannot be started is explained`() {
        fun without(extra: Map<String, String>) = problem(VeldExecutable.find("", null, windows(globalInstall - native + extra, npm)))
        assertTrue(without(emptyMap()).contains("npm rebuild @maayn/veld"))
        assertTrue(without(mapOf("$pkg\\package.json" to "{\"version\": \"2.0.0\"}")).contains("npm rebuild"))
        assertTrue(without(mapOf("$pkg\\package.json" to "{\"version\": \"0.3.21\"}")).contains("is Veld 0.3.21"))
        val script = "C:\\tools\\veld.cmd"
        assertTrue(problem(VeldExecutable.find(script, null, windows(mapOf(script to "@my-veld %*")))).contains("is a script"))
        assertTrue(problem(VeldExecutable.find("/nope/veld", null, Fake(false, null, emptyMap()))).contains("`/nope/veld`"))
    }
}
