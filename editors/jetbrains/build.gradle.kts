import org.jetbrains.intellij.platform.gradle.IntelliJPlatformType
import org.jetbrains.intellij.platform.gradle.TestFrameworkType
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("java")
    id("org.jetbrains.kotlin.jvm") version "2.1.10"
    id("org.jetbrains.intellij.platform") version "2.14.0"
}

group = "dev.veld"
version = "2.0.0"

/** The oldest supported IDE, which the plugin is compiled against, and the newest it is tested with. */
val oldestIde = "2024.3.5"
val newestIde = "2026.1"
val newestIdeBuild = "261.22158.277"

/** An installed copy of the newest IDE, which saves its download: `-PnewestIdePath=...`. */
val newestIdePath = providers.gradleProperty("newestIdePath")

repositories {
    mavenCentral()
    intellijPlatform {
        defaultRepositories()
    }
}

dependencies {
    intellijPlatform {
        create(IntelliJPlatformType.IntellijIdeaCommunity, oldestIde)
        bundledPlugin("org.jetbrains.plugins.textmate")
        bundledPlugin("com.intellij.modules.json")
        plugin("com.redhat.devtools.lsp4ij", "0.19.4")
        testFramework(TestFrameworkType.Platform)
        pluginVerifier()
    }
    testImplementation("junit:junit:4.13.2")
    // The platform's test framework needs it and does not bring it.
    testImplementation("org.opentest4j:opentest4j:1.3.0")
}

intellijPlatform {
    pluginConfiguration {
        ideaVersion {
            sinceBuild = "243"
            untilBuild = provider { null }
        }
    }
    pluginVerification {
        ides {
            create(IntelliJPlatformType.IntellijIdeaCommunity, oldestIde)
            if (newestIdePath.isPresent) local(newestIdePath.get()) else create(IntelliJPlatformType.IntellijIdea, newestIde)
        }
    }
}

// IntelliJ 2024.3 runs on JDK 21.
java {
    toolchain { languageVersion = JavaLanguageVersion.of(21) }
}
kotlin {
    compilerOptions { jvmTarget = JvmTarget.JVM_21 }
}

// Each IDE brings its own Kotlin library. An older one before it on the class path of the tests
// makes the coroutines of a newer IDE fail, and the test wait for ever.
configurations.testRuntimeClasspath {
    exclude(group = "org.jetbrains.kotlin")
}

tasks.test {
    useJUnit()
}

// The same tests inside the newest IDE: `./gradlew testNewestIde`.
val testNewestIde by intellijPlatformTesting.testIde.registering {
    if (newestIdePath.isPresent) {
        localPath = file(newestIdePath.get())
    } else {
        type = IntelliJPlatformType.IntellijIdea
        version = newestIde
    }
    // An IDE under test loads only the bundled plugins that are named.
    plugins {
        bundledPlugin("org.jetbrains.plugins.textmate")
        bundledPlugin("com.intellij.modules.json")
    }
    task {
        useJUnit()
        // Without its test framework an IDE has no base class for most tests, and Gradle, which
        // finds tests by that class, would run fewer of them without a word.
        isScanForTestClasses = false
        include("**/*Test.class")
    }
}

dependencies {
    val configuration = "intellijPlatformTestDependencies_testNewestIde"
    configurations.named(configuration) { exclude(group = "org.jetbrains.kotlin") }
    intellijPlatform {
        testFramework(TestFrameworkType.Platform, newestIdeBuild, configuration)
    }
    // Split from the test framework after 2024.3; the Gradle plugin does not add them by itself.
    for (module in listOf("test-framework-core", "test-framework-common")) {
        configuration("com.jetbrains.intellij.platform:$module:$newestIdeBuild") { isTransitive = false }
    }
}
