package dev.veld.jetbrains

import com.intellij.openapi.util.SystemInfo
import com.intellij.util.EnvironmentUtil
import com.intellij.util.system.CpuArch
import java.io.File
import java.io.IOException

/**
 * Finds the program behind the "Path to veld" setting. The language server and the run console both
 * start what this returns. It follows the rules of the VS Code client (editors/vscode/src/launch.ts):
 * the answer is the absolute path of a native program, because
 * - a process cannot be started from the `veld.cmd` that npm installs on Windows without a shell,
 *   and a shell would interpret `&`, `|` and `%` in file names;
 * - the npm launcher runs the native program as a child of its own, which would outlive a stop;
 * - Windows looks for a bare name in the current directory first, so a `veld.exe` in an opened
 *   project would be started instead of the installed one.
 */
object VeldExecutable {
    sealed interface Result
    data class Found(val exe: String) : Result

    /** Why there is no program to start, in words for the user. */
    data class Missing(val problem: String) : Result

    /** What the search reads from the machine. Tests replace it. */
    interface Host {
        val windows: Boolean

        /** The platform directory of the npm package (distribution/npm/install.js), if there is one. */
        val npmTarget: String?
        val path: String
        val home: String
        fun isFile(file: String): Boolean

        /** The text of a file, or null when it cannot be read. */
        fun read(file: String): String?

        /** The file behind symbolic links. */
        fun real(file: String): String
    }

    /**
     * Finds the program. Blank means `veld` on PATH, a name is looked up on PATH, and a path is used
     * as it is: relative to [base] (the project directory), or to the home directory after `~`.
     */
    fun find(setting: String, base: String?, host: Host = Machine): Result {
        val wanted = unquoted(setting.trim()).ifEmpty { "veld" }
        val isPath = wanted.contains('/') || (host.windows && wanted.contains('\\'))
        val file = if (isPath) atPath(wanted, base, host) else onPath(wanted, host)
        if (file != null) return native(file, host)
        return Missing(if (isPath) "`$wanted` does not exist." else "`$wanted` was not found on PATH.")
    }

    /** A path pasted from Windows Explorer comes in quotes. */
    private fun unquoted(value: String): String =
        if (value.length >= 2 && value.startsWith('"') && value.endsWith('"')) value.substring(1, value.length - 1).trim() else value

    private fun isAbsolute(path: String, host: Host): Boolean =
        if (host.windows) Regex("""^([A-Za-z]:[\\/]|\\\\).*""").matches(path) else path.startsWith("/")

    /** Joins and resolves `.` and `..`, in the notation of [host] and not of this machine. */
    private fun join(dir: String, vararg parts: String, host: Host): String {
        val separator = if (host.windows) "\\" else "/"
        val all = (listOf(dir) + parts).joinToString(separator).let { if (host.windows) it.replace('/', '\\') else it }
        val out = ArrayList<String>()
        for ((i, part) in all.split(separator).withIndex()) {
            when {
                part == "." || (part.isEmpty() && i > 1) -> Unit
                part == ".." && out.size > 1 -> out.removeLast()
                else -> out.add(part)
            }
        }
        return out.joinToString(separator)
    }

    /** The files a name can stand for. Windows adds an extension; a native program goes first. */
    private fun spellings(file: String, host: Host): List<String> =
        if (!host.windows || Regex(""".*\.(exe|cmd|bat|ps1)$""", RegexOption.IGNORE_CASE).matches(file)) listOf(file)
        else listOf("$file.exe", "$file.cmd", "$file.bat")

    private fun atPath(wanted: String, base: String?, host: Host): String? {
        val file = when {
            wanted.startsWith("~/") || wanted.startsWith("~\\") -> join(host.home, wanted.substring(2), host = host)
            isAbsolute(wanted, host) -> join(wanted, host = host)
            base != null -> join(base, wanted, host = host)
            else -> return null
        }
        return spellings(file, host).firstOrNull(host::isFile)
    }

    private fun onPath(name: String, host: Host): String? =
        host.path.split(if (host.windows) ';' else ':')
            .map(::unquoted)
            // A relative entry would find a program inside the opened project.
            .filter { isAbsolute(it, host) }
            .flatMap { spellings(join(it, name, host = host), host) }
            .firstOrNull(host::isFile)

    private val npmLauncher = Regex(""".*[\\/]bin[\\/]veld\.js$""")

    /** npm, pnpm and yarn name it relative to the script: "%dp0%\node_modules\@maayn\veld\bin\veld.js". */
    private val shimLine = Regex(""""%(?:~dp0|dp0%)[\\/]*([^"%]+[\\/]bin[\\/]veld\.js)"""", RegexOption.IGNORE_CASE)

    /** The native program that [file] is or starts. */
    private fun native(file: String, host: Host): Result {
        val isScript = host.windows && !file.endsWith(".exe", ignoreCase = true)
        val launcher = if (isScript) {
            shimLine.find(host.read(file).orEmpty())?.let { join(file, "..", it.groupValues[1], host = host) }
        } else {
            host.real(file)
        }
        return when {
            launcher != null && npmLauncher.matches(launcher) -> npmProgram(join(launcher, "..", "..", host = host), host)
            isScript -> Missing("`$file` is a script, and Veld is only started as a program: choose a `veld.exe`.")
            else -> Found(file)
        }
    }

    /** The program inside the npm package at [root], in the order its launcher uses. */
    private fun npmProgram(root: String, host: Host): Result {
        val name = if (host.windows) "veld.exe" else "veld"
        val places = listOfNotNull(host.npmTarget?.let { join(root, "binaries", it, name, host = host) }, join(root, name, host = host))
        places.firstOrNull(host::isFile)?.let { return Found(it) }
        val manifest = host.read(join(root, "package.json", host = host)).orEmpty()
        val version = Regex(""""version"\s*:\s*"([^"]+)"""").find(manifest)?.groupValues?.get(1)
        if (version != null && (version.substringBefore('.').toIntOrNull() ?: 0) < 2) {
            return Missing("The npm package in `$root` is Veld $version. This plugin needs Veld 2 or later.")
        }
        return Missing("The npm package in `$root` has no program for this computer. Run `npm rebuild @maayn/veld`.")
    }

    /** The computer the IDE runs on. */
    object Machine : Host {
        override val windows: Boolean get() = SystemInfo.isWindows
        override val npmTarget: String?
            get() = when {
                SystemInfo.isWindows && CpuArch.isIntel64() -> "x86_64-pc-windows-msvc"
                SystemInfo.isMac -> if (CpuArch.isArm64()) "aarch64-apple-darwin" else "x86_64-apple-darwin"
                SystemInfo.isLinux && CpuArch.isArm64() -> "aarch64-unknown-linux-musl"
                SystemInfo.isLinux && CpuArch.isIntel64() -> "x86_64-unknown-linux-musl"
                else -> null
            }

        /** From the login shell on macOS and Linux: an IDE started from the desktop has a short PATH. */
        override val path: String get() = EnvironmentUtil.getValue("PATH").orEmpty()
        override val home: String get() = System.getProperty("user.home")
        override fun isFile(file: String): Boolean = File(file).isFile
        override fun read(file: String): String? = try {
            File(file).readText()
        } catch (_: IOException) {
            null
        }

        override fun real(file: String): String = try {
            File(file).canonicalPath
        } catch (_: IOException) {
            file
        }
    }
}
