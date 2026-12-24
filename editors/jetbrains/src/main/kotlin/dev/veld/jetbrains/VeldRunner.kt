package dev.veld.jetbrains

import com.intellij.execution.ExecutionException
import com.intellij.execution.RunContentExecutor
import com.intellij.execution.configurations.GeneralCommandLine
import com.intellij.execution.process.OSProcessHandler
import com.intellij.execution.process.ProcessEvent
import com.intellij.execution.process.ProcessListener
import com.intellij.ide.SaveAndSyncHandler
import com.intellij.openapi.fileEditor.FileDocumentManager
import com.intellij.openapi.project.Project
import com.intellij.openapi.util.Key
import com.intellij.openapi.vfs.VirtualFile
import com.intellij.openapi.vfs.VirtualFileManager
import java.io.File
import java.nio.charset.StandardCharsets

/** Runs `veld` in a run console (the Run tool window), with a rerun and a stop button. */
object VeldRunner {
    /** The process of one command. Every argument reaches `veld` as it is: there is no shell. */
    fun commandLine(exe: String, args: List<String>, workDir: File?): GeneralCommandLine =
        GeneralCommandLine(exe)
            .withParameters(VeldCommands.withNoColor(args))
            .withCharset(StandardCharsets.UTF_8)
            .withWorkDirectory(workDir)

    fun run(project: Project, title: String, args: List<String>, context: VirtualFile? = null) {
        if (!VeldTrust.isGiven(project)) return VeldNotifications.notTrusted(project)
        FileDocumentManager.getInstance().saveAllDocuments()
        val exe = when (val found = VeldExecutable.find(VeldSettings.getInstance().executablePath, project.basePath)) {
            is VeldExecutable.Found -> found.exe
            is VeldExecutable.Missing -> return VeldNotifications.cannotStart(project, found.problem)
        }
        val workDir = VeldProjectDir.find(context?.let { File(it.path) }, project.basePath?.let { File(it) })
        val command = commandLine(exe, args, workDir)
        try {
            // Stop ends the whole process tree at once. A `KillableProcessHandler` only asks
            // (Ctrl+C), and the console never ends when a hook, or Windows, does not pass that on.
            val handler = OSProcessHandler(command)
            handler.addProcessListener(ShowWrittenFiles)
            RunContentExecutor(project, handler)
                .withTitle("Veld: $title")
                .withRerun { run(project, title, args, context) }
                .withStop({ handler.destroyProcess() }, { !handler.isProcessTerminated })
                .run()
        } catch (e: ExecutionException) {
            VeldNotifications.cannotStart(project, "`$exe` could not be run (${e.message}).")
        }
    }
}

/**
 * Makes the IDE look at the disk for what a command wrote. By itself it does so only when its window
 * is activated, and a run console, unlike a run configuration, does not ask for it.
 */
private object ShowWrittenFiles : ProcessListener {
    /** `generate --watch` writes while it runs. Requests that follow each other become one. */
    override fun onTextAvailable(event: ProcessEvent, outputType: Key<*>) = SaveAndSyncHandler.getInstance().scheduleRefresh()

    override fun processTerminated(event: ProcessEvent) {
        VirtualFileManager.getInstance().asyncRefresh()
    }
}
