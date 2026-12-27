package dev.local.androidai

import android.content.Context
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
class DownloadState(val totalBytes: Long) {
    var receivedBytes by mutableStateOf(0L)
    var speedBps by mutableStateOf(0.0)
    var active by mutableStateOf(true)
    var cancelled by mutableStateOf(false)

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

    val catalog = mutableStateListOf<ModelInfo>()
    val downloaded = mutableStateListOf<String>()          // filenames on disk
    val active = mutableStateMapOf<String, DownloadState>() // filename -> state

    var loadingModel by mutableStateOf("")    // filename being loaded
    var loadProgress by mutableStateOf(0.0)
    var loadStatus by mutableStateOf("")
    var loadError by mutableStateOf("")

    private val jobs = mutableMapOf<String, Job>()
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
        val files = modelsDir.listFiles { f -> f.isFile && f.name.endsWith(".gguf", true) }
        files?.sortedBy { it.name }?.forEach { downloaded.add(it.name) }
    }

    fun fileOf(filename: String): File = File(modelsDir, filename)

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

                http.newCall(req).execute().use { resp ->
                    if (!resp.isSuccessful) throw IOException("HTTP ${resp.code}")
                    val len = resp.body?.contentLength() ?: 0L
                    // A 206 means the range was honoured; a 200 means the server
                    // ignored it and we must restart the file from zero.
                    if (existing > 0 && resp.code == 200) state.receivedBytes = 0L
                    val totalReal = if (resp.code == 206) existing + len else len
                    if (totalReal > 0) {
                        // DownloadState.total is a val; replace the object's
                        // progress so the card still shows the right bar.
                        state.receivedBytes = if (resp.code == 206) existing else 0L
                    }
                    val sink = FileOutputStream(part, resp.code == 206)
                    val start = System.nanoTime()
                    val startBytes = state.receivedBytes
                    var lastEmit = 0L
                    val buf = ByteArray(64 * 1024)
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
                    sink.close()
                }
                if (!state.cancelled) {
                    file.delete()
                    if (part.renameTo(file)) {
                        if (!downloaded.contains(model.filename)) downloaded.add(model.filename)
                    }
                } else {
                    // Cancelled: keep the .part so the next download resumes.
                }
            } catch (e: Exception) {
                state.cancelled = true
                android.util.Log.w("android-ai", "download ${model.filename}: ${e.message}")
            } finally {
                state.active = false
                active.remove(model.filename)
                jobs.remove(model.filename)
            }
        }
    }

    fun cancelDownload(model: ModelInfo) {
        active[model.filename]?.cancelled = true
        jobs[model.filename]?.cancel()
        jobs.remove(model.filename)
        active.remove(model.filename)
    }

    fun delete(filename: String) {
        runCatching { fileOf(filename).delete() }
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
