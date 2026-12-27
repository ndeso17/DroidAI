package dev.local.androidai

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

/**
 * Glue between the UI and the Rust gateway: starts/stops the engine with the
 * current settings, loads/unloads a model over the gateway's own `/api/load`
 * and `/api/unload`, and polls `/api/state` for the header.
 *
 * Mirrors what `LlmService` + `LocalApiServerService` did in the Flutter app,
 * except the HTTP server is the Rust one and the lifecycle is an Android
 * foreground service (see LlmEngineService).
 */
class EngineController(
    private val ctx: android.content.Context,
    private val settings: AppSettings,
) {
    /** The Settings store, so screens that only get the controller can read
     *  apiAllInterfaces/tunnelMode (Endpoints screen). */
    val settingsRef: AppSettings get() = settings
    var running by mutableStateOf(false)
    var starting by mutableStateOf(false)
    var port by mutableStateOf(settings.apiPort)
    var modelFile by mutableStateOf("")       // filename loaded in the engine
    var loaded by mutableStateOf(false)
    var busy by mutableStateOf(false)
    var nCtx by mutableStateOf(0)
    var nThreads by mutableStateOf(0)
    var usableMb by mutableStateOf(0L)
    var cores by mutableStateOf(0)
    var error by mutableStateOf("")
    var lastStats by mutableStateOf<JSONObject?>(null)

    val baseUrl: String
        get() = "http://127.0.0.1:$port/v1"

    /** Start (or restart) the server with the current settings. */
    fun start(scope: CoroutineScope) {
        if (starting) return
        starting = true
        error = ""
        scope.launch(Dispatchers.IO) {
            runCatching {
                // A settings change (port/host/ctx/threads) needs a restart: the
                // Rust side keeps one server per process and returns the old
                // port if it is already running.
                val was = runCatching { JSONObject(RustBridge.status()) }.getOrNull()
                val wasPort = was?.optInt("port", 0) ?: 0
                val wasRunning = was?.optBoolean("running", false) ?: false
                // stopEngine joins the server thread, so when it returns the
                // listening socket is closed and the next bind can succeed.
                if (wasRunning) RustBridge.stopEngine()

                val model = modelPath()
                val p = RustBridge.startEngine(
                    modelPath = model,
                    port = settings.apiPort,
                    bindAll = settings.apiAllInterfaces,
                    ctx = settings.ctxSize,
                    threads = settings.threads,
                    apiKey = settings.apiKey,
                )
                withContext(Dispatchers.Main) {
                    port = if (p > 0) p else settings.apiPort
                    running = p > 0
                    starting = false
                    if (p == 0) error = "could not start the engine (port in use?)"
                    modelFile = if (model != null) java.io.File(model).name else ""
                }
                if (p > 0) {
                    // The engine loads the model on a background thread; the
                    // first /api/state may still say loaded:false. Retry a few
                    // times so the chip flips to Running without waiting for
                    // the periodic poll.
                    repeat(6) {
                        delay(700)
                        refresh()
                        if (loaded) return@repeat
                    }
                }
            }.onFailure {
                withContext(Dispatchers.Main) {
                    starting = false
                    running = false
                    error = it.message ?: it.toString()
                }
            }
        }
    }

    private fun modelPath(): String? {
        val sel = settings.selectedModel
        if (sel.isNotBlank()) {
            val f = java.io.File(EngineFiles.modelsDir(ctx), sel)
            if (f.isFile) return f.absolutePath
        }
        return EngineFiles.findModel(ctx)?.absolutePath
    }

    /** Poll `/api/state` (and the JNI status for device facts). */
    fun refresh(scope: CoroutineScope? = null) {
        val work: suspend () -> Unit = {
            runCatching {
                val j = JSONObject(RustBridge.status())
                val st0 = ChatClient.getJson(port, "/api/state")
                withContext(Dispatchers.Main) {
                    usableMb = j.optLong("usable_mb", 0)
                    nCtx = j.optInt("n_ctx", 0)
                    nThreads = j.optInt("n_threads", 0)
                    cores = j.optInt("cores", 0)
                    // running comes from JNI, so the Settings chip is right
                    // even before the first /api/state reply.
                    running = j.optBoolean("running", running) || st0 != null
                }
                val st = st0 ?: return@runCatching
                withContext(Dispatchers.Main) {
                    lastStats = st
                    loaded = st.optBoolean("loaded", false)
                    busy = st.optBoolean("generating", false) || st.optBoolean("busy", false)
                    val path = st.optString("model_path")
                    if (path.isNotBlank() && path != "null") {
                        modelFile = java.io.File(path).name
                        if (settings.selectedModel.isBlank()) {
                            settings.selectedModel = modelFile
                            settings.save()
                        }
                    }
                    if (st.has("n_ctx")) nCtx = st.optInt("n_ctx", nCtx)
                    if (st.has("n_threads")) nThreads = st.optInt("n_threads", nThreads)
                }
            }
        }
        // Always hop to IO: the caller (click lambda, LaunchedEffect) is on main.
        (scope ?: CoroutineScope(Dispatchers.IO)).launch(Dispatchers.IO) { work() }
    }

    private var autoLoadTried = false

    /**
     * After a restart (service or app) the Rust engine runs with the model
     * path configured but nothing loaded yet — `/api/state` says
     * `loaded:false`. Load the previously selected model once, quietly, so the
     * header flips to Running without the user pressing Load in Models.
     */
    fun autoLoadIfNeeded(scope: CoroutineScope) {
        if (autoLoadTried || loaded) return
        autoLoadTried = true
        val name = settings.selectedModel
        if (name.isBlank()) return
        val f = java.io.File(EngineFiles.modelsDir(ctx), name)
        if (!f.isFile) return
        loadModel(scope, name)
    }

    /** Load a model file through the gateway (blocks on a background thread). */
    fun loadModel(scope: CoroutineScope, filename: String, onDone: (Boolean) -> Unit = {}) {
        val file = java.io.File(EngineFiles.modelsDir(ctx), filename)
        if (!file.isFile) {
            error = "file not found: $filename"
            onDone(false)
            return
        }
        loading = filename
        loadProgress = 0.0
        loadStatus = "Preparing…"
        loadError = ""
        scope.launch(Dispatchers.IO) {
            val req = JSONObject()
                .put("path", file.absolutePath)
                .apply {
                    if (settings.ctxSize > 0) put("ctx", settings.ctxSize)
                    if (settings.threads > 0) put("threads", settings.threads)
                }
            val res = ChatClient.postJson(port, "/api/load", req.toString())
            withContext(Dispatchers.Main) {
                loading = ""
                loadProgress = 1.0
                if (res != null && res.optBoolean("loaded", false)) {
                    loaded = true
                    modelFile = filename
                    settings.selectedModel = filename
                    settings.save()
                    loadStatus = "Loaded"
                    onDone(true)
                } else {
                    loadError = res?.optString("error") ?: "load failed"
                    loadStatus = ""
                    onDone(false)
                }
            }
            refresh()
        }
    }

    fun unloadModel(scope: CoroutineScope) {
        scope.launch(Dispatchers.IO) {
            ChatClient.postJson(port, "/api/unload", "{}")
            withContext(Dispatchers.Main) {
                loaded = false
                modelFile = ""
            }
            refresh()
        }
    }

    /** Stop the server (Settings → Local API Server → Stop). */
    fun stop(scope: CoroutineScope) {
        scope.launch(Dispatchers.IO) {
            RustBridge.stopEngine()
            withContext(Dispatchers.Main) {
                running = false
                loaded = false
                busy = false
            }
        }
    }

    // Loading progress mirrors ModelController.loadingProgress in the Flutter
    // app so the top bar can show the same orange banner.
    var loading by mutableStateOf("")
    var loadProgress by mutableStateOf(0.0)
    var loadStatus by mutableStateOf("")
    var loadError by mutableStateOf("")
}
