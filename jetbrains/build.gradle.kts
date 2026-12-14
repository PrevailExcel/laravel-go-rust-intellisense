// Builds the JetBrains plugin (GoLand, RustRover, IntelliJ IDEA, WebStorm...).
// Requires JDK 21. Run: ./gradlew buildPlugin  (gradle wrapper: `gradle wrapper` once)
plugins {
    id("org.jetbrains.kotlin.jvm") version "2.1.20"
    id("org.jetbrains.intellij.platform") version "2.10.4"
}

group = "dev.prevailexcel"
version = providers.gradleProperty("pluginVersion").get()

kotlin { jvmToolchain(21) }

repositories {
    mavenCentral()
    intellijPlatform { defaultRepositories() }
}

dependencies {
    intellijPlatform {
        // The LSP API ships in the IntelliJ-based IDEs; build against IDEA, run in GoLand/RustRover.
        intellijIdeaUltimate("2025.2.4")
    }
}

intellijPlatform {
    pluginConfiguration {
        version = project.version.toString()
        ideaVersion {
            sinceBuild = "252"
        }
    }
    publishing {
        token = providers.environmentVariable("JETBRAINS_MARKETPLACE_TOKEN")
    }
}

// Bundle release binaries when present: bin/<target>/laravel-go-rust-ls[.exe]
tasks.named<org.jetbrains.intellij.platform.gradle.tasks.PrepareSandboxTask>("prepareSandbox") {
    from(layout.projectDirectory.dir("bin")) {
        into(pluginName.map { "$it/bin" })
    }
}
