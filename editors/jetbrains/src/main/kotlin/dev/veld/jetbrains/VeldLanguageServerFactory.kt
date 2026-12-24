package dev.veld.jetbrains

import com.intellij.openapi.project.Project
import com.redhat.devtools.lsp4ij.LanguageServerFactory
import com.redhat.devtools.lsp4ij.server.CannotStartProcessException
import com.redhat.devtools.lsp4ij.server.ProcessStreamConnectionProvider
import com.redhat.devtools.lsp4ij.server.StreamConnectionProvider

/** Starts `veld lsp` over stdio. Every language feature comes from that server. */
class VeldLanguageServerFactory : LanguageServerFactory {
    override fun createConnectionProvider(project: Project): StreamConnectionProvider =
        VeldConnectionProvider(project, VeldSettings.getInstance().executablePath)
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
