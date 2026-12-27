package dev.local.androidai

import android.content.Context
import java.io.File

/**
 * Locates the `.gguf` model. Scoped storage means the app can only read its
 * own external files dir without a permission prompt, so that is the place
 * `build-android.sh` tells you to push the model to. `/sdcard/Download` and
 * `/sdcard/AI` are still checked last, in case a device grants access.
 */
object EngineFiles {
    /** Where downloads go: the app's own external files dir (scoped storage). */
    fun modelsDir(ctx: Context): File =
        (ctx.getExternalFilesDir(null) ?: ctx.filesDir).also { it.mkdirs() }

    fun findModel(ctx: Context): File? {
        val dirs = listOfNotNull(
            ctx.getExternalFilesDir(null),
            ctx.filesDir,
            File("/sdcard/Android/data/${ctx.packageName}/files"),
            File("/storage/emulated/0/Android/data/${ctx.packageName}/files"),
            File("/sdcard/Download"),
            File("/storage/emulated/0/Download"),
            File("/sdcard/AI"),
            File("/storage/emulated/0/AI"),
        ).distinctBy { it.absolutePath }

        for (dir in dirs) {
            val best = dir.listFiles { f -> f.isFile && f.name.endsWith(".gguf", ignoreCase = true) }
                ?.maxByOrNull { it.length() }
            if (best != null) return best
        }
        return null
    }
}
