package dev.prevailexcel.laravelgorust

import com.intellij.execution.configurations.GeneralCommandLine
import com.intellij.execution.configurations.PathEnvironmentVariableUtil
import com.intellij.ide.plugins.PluginManagerCore
import com.intellij.notification.NotificationGroupManager
import com.intellij.notification.NotificationType
import com.intellij.openapi.extensions.PluginId
import com.intellij.openapi.project.Project
import com.intellij.openapi.project.guessProjectDir
import com.intellij.openapi.util.SystemInfo
import com.intellij.openapi.vfs.VirtualFile
import com.intellij.platform.lsp.api.LspServerSupportProvider
import com.intellij.platform.lsp.api.ProjectWideLspServerDescriptor
import java.io.File

private const val BIN = "laravel-go-rust-ls"
private const val PLUGIN_ID = "dev.prevailexcel.laravel-go-rust-intellisense"

/** Starts the server for Go, Rust and view template files of a Laravel Go / Laravel Rust app. */
class LaravelGoRustLspServerSupportProvider : LspServerSupportProvider {
    override fun fileOpened(
        project: Project,
        file: VirtualFile,
        serverStarter: LspServerSupportProvider.LspServerStarter,
    ) {
        if (!isSupported(file) || !isLaravelApp(project)) return
        val binary = findBinary()
        if (binary == null) {
            warnMissing(project)
            return
        }
        serverStarter.ensureServerStarted(LaravelGoRustLspServerDescriptor(project, binary))
    }
}

class LaravelGoRustLspServerDescriptor(project: Project, private val binary: String) :
    ProjectWideLspServerDescriptor(project, "Laravel Go & Rust IntelliSense") {

    override fun isSupportedFile(file: VirtualFile): Boolean = isSupported(file)

    override fun createCommandLine(): GeneralCommandLine =
        GeneralCommandLine(binary, "--stdio").withWorkDirectory(project.basePath)

    override fun createInitializationOptions(): Any = mapOf("routeList" to true, "envInfo" to true)
}

internal fun isSupported(file: VirtualFile): Boolean = when (file.extension) {
    "go", "rs" -> true
    "html" -> file.path.replace('\\', '/').contains("/resources/views/")
    else -> false
}

/** Looks for go.mod requiring go.laravel.com or Cargo.toml using laravel-rust, at the root or one level down. */
internal fun isLaravelApp(project: Project): Boolean {
    val root = project.guessProjectDir() ?: return false
    val candidates = sequenceOf(root) + root.children.asSequence().filter { it.isDirectory }
    return candidates.any { dir ->
        val goMod = dir.findChild("go.mod")?.let { String(it.contentsToByteArray()) } ?: ""
        val cargo = dir.findChild("Cargo.toml")?.let { String(it.contentsToByteArray()) } ?: ""
        goMod.contains("go.laravel.com") || cargo.contains("laravel-rust")
    }
}

/** The binary bundled in the plugin, else one on PATH or in ~/.cargo/bin and ~/go/bin. */
internal fun findBinary(): String? {
    val exe = if (SystemInfo.isWindows) "$BIN.exe" else BIN
    val target = when {
        SystemInfo.isWindows -> "x86_64-pc-windows-msvc"
        SystemInfo.isMac && SystemInfo.isAarch64 -> "aarch64-apple-darwin"
        SystemInfo.isMac -> "x86_64-apple-darwin"
        SystemInfo.isAarch64 -> "aarch64-unknown-linux-gnu"
        else -> "x86_64-unknown-linux-gnu"
    }
    PluginManagerCore.getPlugin(PluginId.getId(PLUGIN_ID))?.pluginPath?.resolve("bin/$target/$exe")?.toFile()?.let {
        if (it.isFile) {
            it.setExecutable(true)
            return it.absolutePath
        }
    }
    PathEnvironmentVariableUtil.findInPath(exe)?.let { return it.absolutePath }
    val home = System.getProperty("user.home")
    return listOf("$home/.cargo/bin/$exe", "$home/go/bin/$exe", "$home/.local/bin/$exe")
        .map(::File)
        .firstOrNull { it.isFile }
        ?.absolutePath
}

private var warned = false

private fun warnMissing(project: Project) {
    if (warned) return
    warned = true
    NotificationGroupManager.getInstance()
        .getNotificationGroup("Laravel Go & Rust IntelliSense")
        .createNotification(
            "Laravel Go & Rust IntelliSense",
            "Could not find $BIN. Download it from github.com/PrevailExcel/laravel-go-rust-intellisense/releases and put it on your PATH.",
            NotificationType.WARNING,
        )
        .notify(project)
}
