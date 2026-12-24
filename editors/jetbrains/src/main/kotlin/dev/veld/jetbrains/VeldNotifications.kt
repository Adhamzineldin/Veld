package dev.veld.jetbrains

import com.intellij.notification.NotificationAction
import com.intellij.notification.NotificationGroupManager
import com.intellij.notification.NotificationType
import com.intellij.openapi.options.ShowSettingsUtil
import com.intellij.openapi.project.Project

object VeldNotifications {
    private const val GROUP = "Veld"

    fun notTrusted(project: Project) {
        NotificationGroupManager.getInstance()
            .getNotificationGroup(GROUP)
            .createNotification("Veld was not started", VeldTrust.PROBLEM, NotificationType.WARNING)
            .notify(project)
    }

    /** Says why `veld` cannot be started. [problem] is a sentence. */
    fun cannotStart(project: Project?, problem: String) {
        NotificationGroupManager.getInstance()
            .getNotificationGroup(GROUP)
            .createNotification(
                "Veld cannot be started",
                "$problem Install Veld or set the path to the executable.",
                NotificationType.ERROR,
            )
            .addAction(
                NotificationAction.createSimple("Open settings") {
                    ShowSettingsUtil.getInstance().showSettingsDialog(project, VeldConfigurable::class.java)
                },
            )
            .notify(project)
    }
}
