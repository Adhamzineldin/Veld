package dev.veld.jetbrains

import com.intellij.openapi.fileTypes.FileTypeManager
import com.intellij.testFramework.fixtures.BasePlatformTestCase
import com.redhat.devtools.lsp4ij.server.CannotStartProcessException

class VeldPluginTest : BasePlatformTestCase() {
    fun testVeldFileTypeIsRegisteredForVeldFiles() {
        val type = FileTypeManager.getInstance().getFileTypeByFileName("hello.veld")
        assertSame(VeldFileType, type)
        assertNotNull(type.icon)
    }

    fun testMissingExecutableStopsTheServerWithTheReason() {
        val provider = VeldConnectionProvider(project, "/definitely/not/here/veld")
        val error = runCatching { provider.start() }.exceptionOrNull()
        assertInstanceOf(error, CannotStartProcessException::class.java)
        assertTrue(error!!.message, error.message!!.contains("does not exist"))
    }

    fun testTheFactoryIsRegisteredUnderTheIdThatRestartsUse() {
        val xml = VeldPluginTest::class.java.getResource("/META-INF/plugin.xml")!!.readText()
        assertTrue(xml.contains("<server id=\"${VeldLanguageServerFactory.SERVER_ID}\""))
    }
}
