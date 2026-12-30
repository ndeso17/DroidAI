package dev.local.androidai

import android.content.Context
import android.os.Build
import android.os.Environment
import java.io.File

/**
 * Locates `.gguf` models. Downloads and imports live in the app's own
 * external files dir (the only path scoped storage lets the app read with
 * no permission). Models the user already keeps in shared folders such as
 * `/sdcard/AI` or `/sdcard/Download` are picked up too, but reading those
 * needs the all-files-access grant (Settings → Folder AI in the Models
 * tab); without it `listFiles` on them simply returns null and they are
 * skipped. The Rust side already allowlists these same directories for
 * `/api/load`, so a model found here can be loaded in place, no copy.
 */
object EngineFiles {
    /** Where downloads and imports go: the app's own external files dir. */
    fun modelsDir(ctx: Context): File =
        (ctx.getExternalFilesDir(null) ?: ctx.filesDir).also { it.mkdirs() }

    /** Shared folders scanned for models the user downloaded themselves. */
    fun sharedDirs(): List<File> = listOf(
        File("/storage/emulated/0/AI"),
        File("/sdcard/AI"),
        File("/storage/emulated/0/Download"),
        File("/sdcard/Download"),
    ).distinctBy { it.absolutePath }

    /** Every directory a loadable model may live in, app dir first. */
    fun allModelDirs(ctx: Context): List<File> =
        (listOf(modelsDir(ctx), ctx.filesDir) + sharedDirs())
            .distinctBy { it.absolutePath }

    /** True when the user granted all-files access, so /sdcard/AI is readable. */
    fun hasAllFilesAccess(): Boolean =
        Build.VERSION.SDK_INT < Build.VERSION_CODES.R ||
            Environment.isExternalStorageManager()

    /**
     * Shared folder that downloaded/imported models are copied into, or null
     * when that is not possible. `/sdcard/AI` is only writable with the
     * all-files-access grant; without it downloads stay in the app dir.
     * `writeShared` is the user's opt-in (Settings -> Models), off by default
     * so an existing install keeps its files where they already are.
     */
    fun sharedWriteDir(writeShared: Boolean): File? {
        if (!writeShared || !hasAllFilesAccess()) return null
        val dir = File("/storage/emulated/0/AI")
        if (!dir.isDirectory && !dir.mkdirs()) return null
        return if (dir.canWrite()) dir else null
    }

    /** Resolve a model filename to its file, app dir first, then shared dirs. */
    fun resolve(ctx: Context, filename: String): File? {
        if (filename.isBlank() || filename.contains('/') || filename.contains('\\')) return null
        for (dir in allModelDirs(ctx)) {
            val f = File(dir, filename)
            if (f.isFile) return f
        }
        return null
    }

    fun findModel(ctx: Context): File? {
        for (dir in allModelDirs(ctx)) {
            val best = dir.listFiles { f -> f.isFile && f.name.endsWith(".gguf", ignoreCase = true) }
                ?.maxByOrNull { it.length() }
            if (best != null) return best
        }
        return null
    }
}
