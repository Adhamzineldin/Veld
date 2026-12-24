package dev.veld.jetbrains

import com.intellij.openapi.project.Project
import com.intellij.openapi.project.ProjectManager
import com.redhat.devtools.lsp4ij.LanguageServerFactory
import com.redhat.devtools.lsp4ij.LanguageServerManager
import com.redhat.devtools.lsp4ij.server.CannotStartProcessException
import com.redhat.devtools.lsp4ij.server.ProcessStreamConnectionProvider
import com.redhat.devtools.lsp4ij.server.StreamConnectionProvider

/** Starts `veld lsp` over stdio. Every language feature comes from that server. */
class VeldLanguageServerFactory : LanguageServerFactory {
    override fun createConnectionProvider(project: Project): StreamConnectionProvider =
        VeldConnectionProvider(project, VeldSettings.getInstance().executablePath)

    companion object {
        /** The id of the server in plugin.xml. */
        const val SERVER_ID = "veld"

        /** Starts the server of every open project again, for a changed setting. */
        fun restartAll() = ProjectManager.getInstance().openProjects.forEach(::restart)

        /**
         * Starts the server, again if it runs. `LanguageServerManager.stop` is not for this: it also
         * disables the server, and one that never ran in this window would stay disabled.
         */
        fun restart(project: Project) {
            val options = LanguageServerManager.StartOptions().setForceRestart(true)
            LanguageServerManager.getInstance(project).start(SERVER_ID, options)
        }
    }
}

class VeldConnectionProvider(
    private val project: Project?,
    private val configured: String,
) : ProcessStreamConnectionProvider() {

    /** The program is looked up at each start, so installing Veld and restarting the server is enough. */
    override fun start() {
        // Without a message: the IDE already says that the project is in safe mode.
        if (project != null && !VeldTrust.isGiven(project)) throw CannotStartProcessException(VeldTrust.PROBLEM)
        when (val found = VeldExecutable.find(configured, project?.basePath)) {
            is VeldExecutable.Found -> {
                commands = listOf(found.exe, "lsp")
                workingDirectory = project?.basePath
                super.start()
            }
            is VeldExecutable.Missing -> {
                VeldNotifications.cannotStart(project, found.problem)
                throw CannotStartProcessException(found.problem)
            }
        }
    }
}
