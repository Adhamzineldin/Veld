package dev.veld.jetbrains

import com.intellij.ide.impl.isTrusted
import com.intellij.ide.trustedProjects.TrustedProjectsListener
import com.intellij.openapi.project.Project

/**
 * Nothing is started for a project that the user does not trust. A path in the settings may be
 * relative to the project, which could then bring its own `veld`, and `veld generate` runs the hooks
 * of the project.
 */
object VeldTrust {
    const val PROBLEM = "The project is not trusted, and Veld runs programs of the project."

    // Deprecated in 2026.1, but the function that replaces it is not in 2024.3.
    @Suppress("DEPRECATION")
    fun isGiven(project: Project): Boolean = project.isTrusted()
}

/** Starts the server that was refused before the user trusted the project. */
class VeldTrustListener : TrustedProjectsListener {
    override fun onProjectTrusted(project: Project) = VeldLanguageServerFactory.restart(project)
}
