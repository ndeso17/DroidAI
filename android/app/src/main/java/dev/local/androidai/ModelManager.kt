package dev.local.androidai

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.util.concurrent.TimeUnit

/** One catalog entry (same shape as Uncensored Local AI's `AiModelInfo`). */
data class ModelInfo(
    val id: String,
    val name: String,
    val filename: String,
    val url: String,
    val sizeGb: Double,
    val minRamGb: Double,
    val label: String,      // UNCENSORED | STANDARD
    val badge: String,      // RECOMMENDED · FASTEST | HERETIC | LIGHTWEIGHT | ""
    val systemPrompt: String,
    val recommended: Boolean,
) {
    val isUncensored: Boolean get() = label == "UNCENSORED"
}

/** Download progress for one file; a Compose snapshot object so the card redraws. */
class DownloadState(totalBytes: Long) {
    // Corrected from the server's Content-Length on the first response; the
    // catalog's sizeGb is only an estimate.
    var totalBytes by mutableStateOf(totalBytes)
    var receivedBytes by mutableStateOf(0L)
    var speedBps by mutableStateOf(0.0)
    var active by mutableStateOf(true)
    var cancelled by mutableStateOf(false)
    var error by mutableStateOf("")

    val percent: Double
        get() = if (totalBytes > 0) receivedBytes.toDouble() / totalBytes * 100.0 else 0.0
    val speedStr: String get() = "%.1f MB/s".format(speedBps / (1024 * 1024))
    val downloadedStr: String get() = "%.1f MB".format(receivedBytes / (1024.0 * 1024.0))
    val totalStr: String get() = if (totalBytes > 0) "%.1f GB".format(totalBytes / (1024.0 * 1024.0 * 1024.0)) else "?"
    val remainingStr: String
        get() = if (totalBytes > 0) "%.1f MB".format((totalBytes - receivedBytes) / (1024.0 * 1024.0)) else "?"
    val etaStr: String
        get() = if (speedBps > 1.0 && totalBytes > 0) {
            val s = ((totalBytes - receivedBytes) / speedBps).toLong().coerceAtLeast(0)
            when {
                s >= 3600 -> "%dh %02dm".format(s / 3600, (s % 3600) / 60)
                s >= 60 -> "%dm %02ds".format(s / 60, s % 60)
                else -> "%ds".format(s)
            }
        } else "—"
}

/**
 * Model catalog, downloads and on-disk discovery.
 *
 * Ported from `ModelManager`: the catalog comes from
 * `assets/models_catalog.json` (same file, so the same HuggingFace URLs),
 * downloads go to `.part` with a `Range` header so a killed app resumes, and
 * a finished download is renamed in place. Files live in
 * `getExternalFilesDir(null)` — the only path scoped storage lets the app
 * read without a permission prompt.
 */
class ModelManager(private val ctx: Context) {
    /**
     * When true (and all-files access is granted), a finished download/import
     * is moved into `/sdcard/AI` so the file is visible outside the app.
     * Off by default: scoped storage keeps downloads in the app's own dir.
     */
    var writeShared: Boolean = false

    val catalog = mutableStateListOf<ModelInfo>()
    val downloaded = mutableStateListOf<String>()          // filenames on disk
    val active = mutableStateMapOf<String, DownloadState>() // filename -> state

    // filename -> absolute path for models found in shared folders
    // (/sdcard/AI, /sdcard/Download). Those load in place; the app never
    // copies or deletes them.
    val externalPaths = mutableStateMapOf<String, String>()

    // Import (file picker) progress, shown as a banner in the Models tab.
    var importName by mutableStateOf("")
    var importState by mutableStateOf<DownloadState?>(null)
    var importError by mutableStateOf("")


    var loadingModel by mutableStateOf("")    // filename being loaded
    var loadProgress by mutableStateOf(0.0)
    var loadStatus by mutableStateOf("")
    var loadError by mutableStateOf("")

    private val jobs = mutableMapOf<String, Job>()
    // Live OkHttp calls, so Cancel can close the socket immediately instead
    // of waiting for the next read (read timeout is 60 s).
    private val calls = mutableMapOf<String, okhttp3.Call>()
    private val http = OkHttpClient.Builder()
        .connectTimeout(15, TimeUnit.SECONDS)
        .readTimeout(60, TimeUnit.SECONDS)
        .build()

    val modelsDir: File
        get() = (ctx.getExternalFilesDir(null) ?: ctx.filesDir).also { it.mkdirs() }

    init {
        loadCatalog()
        scanDownloaded()
    }

    private fun loadCatalog() {
        runCatching {
            val raw = ctx.assets.open("models_catalog.json").bufferedReader().use { it.readText() }
            val arr = JSONArray(raw)
            for (i in 0 until arr.length()) {
                val o = arr.getJSONObject(i)
                catalog.add(
                    ModelInfo(
                        id = o.optString("id"),
                        name = o.optString("name"),
                        filename = o.optString("filename"),
                        url = o.optString("url"),
                        sizeGb = o.optDouble("sizeGb", 0.0),
                        minRamGb = o.optDouble("minRamGb", 0.0),
                        label = o.optString("label", "STANDARD"),
                        badge = o.optString("badge", ""),
                        systemPrompt = o.optString("systemPrompt", ""),
                        recommended = o.optBoolean("recommended", false),
                    )
                )
            }
        }
    }

    fun scanDownloaded() {
        downloaded.clear()
        externalPaths.clear()
        val seen = mutableSetOf<String>()
        for (dir in EngineFiles.allModelDirs(ctx)) {
            // Shared dirs return null until all-files access is granted.
            val files = dir.listFiles { f -> f.isFile && f.name.endsWith(".gguf", true) }
                ?.sortedBy { it.name } ?: continue
            for (f in files) {
                if (!seen.add(f.name)) continue
                downloaded.add(f.name)
                if (dir.absolutePath != modelsDir.absolutePath) {
                    externalPaths[f.name] = f.absolutePath
                }
            }
        }
    }

    fun fileOf(filename: String): File =
        EngineFiles.resolve(ctx, filename) ?: File(modelsDir, filename)

    fun isExternal(filename: String): Boolean = externalPaths.containsKey(filename)

    /**
     * Import a `.gguf` picked with the system file picker (SAF), so models
     * can come from anywhere the user can browse, with no storage
     * permission and no manual copy into Android/data. Copied to `.part`
     * first and only renamed after size and GGUF magic check out, same as
     * a download.
     */
    fun importModel(scope: CoroutineScope, uri: Uri) {
        if (importState?.active == true) return
        importError = ""
        scope.launch(Dispatchers.IO) {
            try {
                var displayName = ""
                var size = -1L
                ctx.contentResolver.query(uri, null, null, null, null)?.use { c ->
                    if (c.moveToFirst()) {
                        val ni = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                        if (ni >= 0) displayName = c.getString(ni) ?: ""
                        val si = c.getColumnIndex(OpenableColumns.SIZE)
                        if (si >= 0 && !c.isNull(si)) size = c.getLong(si)
                    }
                }
                val clean = displayName.substringAfterLast('/').substringAfterLast('\\')
                    .replace(Regex("[^A-Za-z0-9._-]"), "_")
                if (!clean.endsWith(".gguf", true)) {
                    importError = "Bukan file .gguf: ${displayName.ifBlank { uri.lastPathSegment ?: "?" }}"
                    return@launch
                }
                // Never overwrite an existing model: name-1.gguf, name-2.gguf…
                var filename = clean
                var n = 1
                while (File(modelsDir, filename).exists()) {
                    filename = clean.removeSuffix(".gguf").removeSuffix(".GGUF") + "-$n.gguf"
                    n++
                }
                val state = DownloadState(size.coerceAtLeast(0))
                importName = filename
                importState = state
                val part = File(modelsDir, "$filename.part")
                val started = System.nanoTime()
                var copied = 0L
                val input = ctx.contentResolver.openInputStream(uri)
                    ?: throw IOException("tidak bisa membuka file")
                input.use { ins ->
                    FileOutputStream(part).use { out ->
                        val buf = ByteArray(1024 * 1024)
                        while (isActive) {
                            val read = ins.read(buf)
                            if (read < 0) break
                            out.write(buf, 0, read)
                            copied += read
                            state.receivedBytes = copied
                            val secs = (System.nanoTime() - started) / 1e9
                            if (secs > 0) state.speedBps = copied / secs
                        }
                    }
                }
                if (size > 0 && copied != size) {
                    throw IOException("copy tidak lengkap: $copied dari $size byte")
                }
                if (!hasGgufMagic(part)) throw IOException("header GGUF tidak valid")
                val dest = File(modelsDir, filename)
                if (!part.renameTo(dest)) throw IOException("gagal menyimpan model")
                val landed = moveToShared(dest)
                state.active = false
                scanDownloaded()
                if (landed != dest && landed.isFile) {
                    if (!downloaded.contains(landed.name)) downloaded.add(landed.name)
                    externalPaths[landed.name] = landed.absolutePath
                }
            } catch (e: Exception) {
                importState?.active = false
                importState?.error = e.message ?: e.toString()
                importError = "Import gagal: ${e.message ?: e}"
            }
        }
    }

    fun catalogInfo(filename: String): ModelInfo? = catalog.firstOrNull { it.filename == filename }

    fun downloadedInfo(): List<ModelInfo> =
        downloaded.map { fn -> catalogInfo(fn) ?: ModelInfo("local:" + fn, fn.removeSuffix(".gguf"), fn, "", 0.0, 0.0, "CUSTOM", "", "", false) }

    /** Start (or resume) a download. No-op when already downloading. */
    fun download(scope: CoroutineScope, model: ModelInfo) {
        if (active.containsKey(model.filename)) return
        val file = fileOf(model.filename)
        val part = File(modelsDir, model.filename + ".part")
        // HuggingFace sends the real size in Content-Length; the catalog's
        // sizeGb is a guess, so let the first response correct it.
        val total = (model.sizeGb * 1024.0 * 1024.0 * 1024.0).toLong()
        val state = DownloadState(total.coerceAtLeast(0))
        state.receivedBytes = if (part.isFile) part.length() else 0L
        active[model.filename] = state

        jobs[model.filename] = scope.launch(Dispatchers.IO) {
            try {
                val existing = if (part.isFile) part.length() else 0L
                val req = Request.Builder().url(model.url).apply {
                    if (existing > 0) header("Range", "bytes=$existing-")
                }.build()

                val call = http.newCall(req)
                calls[model.filename] = call
                // Expected final size, from the server when it tells us.
                var expectedBytes = 0L
                call.execute().use { resp ->
                    if (!resp.isSuccessful) throw IOException("HTTP ${resp.code}")
                    val len = resp.body?.contentLength() ?: 0L
                    // A 206 means the range was honoured; a 200 means the server
                    // ignored it and we must restart the file from zero.
                    val resumed = existing > 0 && resp.code == 206
                    state.receivedBytes = if (resumed) existing else 0L
                    expectedBytes = when {
                        len > 0 && resumed -> existing + len
                        len > 0 -> len
                        else -> state.totalBytes
                    }
                    if (expectedBytes > 0) state.totalBytes = expectedBytes
                    val start = System.nanoTime()
                    val startBytes = state.receivedBytes
                    var lastEmit = 0L
                    val buf = ByteArray(64 * 1024)
                    FileOutputStream(part, resumed).use { sink ->
                        resp.body?.byteStream()?.use { input ->
                            while (isActive) {
                                if (state.cancelled) break
                                val n = input.read(buf)
                                if (n < 0) break
                                sink.write(buf, 0, n)
                                state.receivedBytes += n
                                val now = System.nanoTime()
                                if (now - lastEmit > 300_000_000L) {
                                    val dt = (now - start) / 1e9
                                    state.speedBps = (state.receivedBytes - startBytes) / dt.coerceAtLeast(0.001)
                                    lastEmit = now
                                }
                            }
                        }
                        sink.flush()
                    }
                }
                if (!state.cancelled) {
                    // Verify before promoting .part to .gguf: a stream that
                    // ends early must stay resumable, not become a corrupt
                    // "downloaded" model that fails mysteriously at load.
                    val actual = if (part.isFile) part.length() else 0L
                    if (expectedBytes > 0 && actual != expectedBytes) {
                        throw IOException(
                            "incomplete download: $actual of $expectedBytes bytes (kept .part to resume)"
                        )
                    }
                    if (!hasGgufMagic(part)) {
                        throw IOException("downloaded file is not a GGUF model (bad header)")
                    }
                    file.delete()
                    if (!part.renameTo(file)) {
                        throw IOException("could not move finished download into place")
                    }
                    val landed = moveToShared(file)
                    scanDownloaded()
                    // FUSE can still hide a file that was just created, so the
                    // scan above may not see it yet. The move verified size and
                    // magic, so add it by hand to keep the UI in step.
                    if (landed != file && landed.isFile) {
                        if (!downloaded.contains(landed.name)) downloaded.add(landed.name)
                        externalPaths[landed.name] = landed.absolutePath
                    }
                }
                // Cancelled: keep the .part so the next download resumes.
            } catch (e: Exception) {
                if (!state.cancelled) {
                    state.error = e.message ?: e.toString()
                    android.util.Log.w("android-ai", "download ${model.filename}: ${e.message}")
                }
            } finally {
                state.active = false
                active.remove(model.filename)
                jobs.remove(model.filename)
                calls.remove(model.filename)
            }
        }
    }

    /**
     * Move a finished model from the app dir into `/sdcard/AI` when the user
     * opted in and the grant allows writing there. Copies (not rename) because
     * the two paths are on different storage mounts; the source is deleted only
     * after the copy is verified, so a failure never loses the model.
     */
    private fun moveToShared(file: File): File {
        val dir = EngineFiles.sharedWriteDir(writeShared) ?: return file
        val dest = File(dir, file.name)
        if (dest.exists()) return file // never overwrite the user's copy
        return try {
            val tmp = File(dir, file.name + ".part")
            file.inputStream().use { ins ->
                FileOutputStream(tmp).use { out -> ins.copyTo(out, 1 shl 20) }
            }
            if (tmp.length() != file.length() || !hasGgufMagic(tmp)) {
                tmp.delete()
                return file
            }
            if (!tmp.renameTo(dest)) {
                tmp.delete()
                return file
            }
            file.delete()
            dest
        } catch (e: Exception) {
            android.util.Log.w("android-ai", "move to shared dir failed: ${e.message}")
            file
        }
    }

    /** GGUF files start with the ASCII magic "GGUF". */
    private fun hasGgufMagic(f: File): Boolean = runCatching {
        f.inputStream().use { input ->
            val head = ByteArray(4)
            input.read(head) == 4 && String(head, Charsets.US_ASCII) == "GGUF"
        }
    }.getOrDefault(false)

    fun cancelDownload(model: ModelInfo) {
        active[model.filename]?.cancelled = true
        calls[model.filename]?.cancel()
        jobs[model.filename]?.cancel()
        // active/jobs/calls entries are removed by the job's finally block.
    }

    fun delete(filename: String) {
        // Models in shared folders (/sdcard/AI) are the user's master
        // copies: never delete those from inside the app.
        if (isExternal(filename)) {
            importError = "$filename ada di folder bersama, tidak dihapus dari aplikasi. " +
                "Hapus lewat aplikasi Files kalau memang mau."
            return
        }
        runCatching { File(modelsDir, filename).delete() }
        runCatching { File(modelsDir, filename + ".part").delete() }
        downloaded.remove(filename)
    }

    fun clearCache() {
        // The app has no separate cache dir for models; drop cancelled .part
        // files and any stray tmp files from the models dir.
        modelsDir.listFiles()?.filter { it.name.endsWith(".part") || it.name.endsWith(".tmp") }
            ?.forEach { it.delete() }
        scanDownloaded()
    }

    fun totalBytes(): Long = downloaded.sumOf { fileOf(it).length() }
}
