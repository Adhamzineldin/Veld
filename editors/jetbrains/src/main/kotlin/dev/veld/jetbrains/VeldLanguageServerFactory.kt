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
        fun restartAll() {
            for (project in ProjectManager.getInstance().openProjects) {
                val servers = LanguageServerManager.getInstance(project)
                servers.stop(SERVER_ID)
                servers.start(SERVER_ID)
            }
        }
    }
}

class VeldConnectionProvider(
    private val project: Project?,
    private val configured: String,
) : ProcessStreamConnectionProvider() {

    /** The program is looked up at each start, so installing Veld and restarting the server is enough. */
    override fun start() {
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
