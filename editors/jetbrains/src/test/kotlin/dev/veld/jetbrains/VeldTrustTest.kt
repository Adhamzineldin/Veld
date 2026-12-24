package dev.veld.jetbrains

import com.intellij.ide.impl.isTrusted
import com.intellij.ide.impl.setTrusted
import com.intellij.notification.Notification
import com.intellij.notification.Notifications
import com.intellij.testFramework.fixtures.BasePlatformTestCase
import com.redhat.devtools.lsp4ij.server.CannotStartProcessException

@Suppress("DEPRECATION")
class VeldTrustTest : BasePlatformTestCase() {
    override fun setUp() {
        super.setUp()
        project.setTrusted(false)
    }

    override fun tearDown() {
        try {
            project.setTrusted(true)
        } finally {
            super.tearDown()
        }
    }

    fun `test nothing is started for a project that is not trusted`() {
        assertFalse(project.isTrusted())
        try {
            VeldConnectionProvider(project, "veld").start()
            fail("the server was started")
        } catch (e: CannotStartProcessException) {
            assertEquals(VeldTrust.PROBLEM, e.message)
        }
        val said = mutableListOf<String>()
        project.messageBus.connect(testRootDisposable).subscribe(
            Notifications.TOPIC,
            object : Notifications {
                override fun notify(notification: Notification) {
                    said += notification.content
                }
            },
        )
        VeldRunner.run(project, "Generate", VeldCommands.GENERATE.args)
        assertEquals(listOf(VeldTrust.PROBLEM), said)
    }
}
