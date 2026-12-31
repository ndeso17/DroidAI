package dev.local.androidai

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Error
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

/**
 * API endpoints screen, ported from `screens/api_endpoints_screen.dart`:
 * server status banner, the OpenAI-compatible paths with a one-tap "Test"
 * that hits `/health` or `/v1/models` through the loopback port, and a curl
 * snippet for the chat endpoint.
 */
@Composable
fun ApiEndpointsScreen(engine: EngineController, onBack: () -> Unit) {
    val scope = rememberCoroutineScope()
    val ctx = LocalContext.current
    val running = engine.running
    var testing by remember { mutableStateOf("") }
    var result by remember { mutableStateOf("") }

    fun test(path: String) {
        testing = path
        result = "Fetching…"
        // OkHttp's execute() blocks: it must not run on the main thread
        // (NetworkOnMainThreadException), so hop to IO for both the port
        // lookup and the request.
        scope.launch(Dispatchers.IO) {
            val port = engine.port
            val body = if (path == "/v1/tools/run") {
                ChatClient.postJson(
                    port,
                    path,
                    "{\"model\":\"local\",\"messages\":[{\"role\":\"user\",\"content\":\"hi\"}]," +
                        "\"tools\":[{\"type\":\"function\",\"function\":{\"name\":\"noop\",\"parameters\":{\"type\":\"object\"}}}]," +
                        "\"max_tokens\":32}",
                )?.toString()
            } else {
                ChatClient.getText(port, path)
            }
            withContext(Dispatchers.Main) {
                testing = ""
                result = if (body == null) "No response from 127.0.0.1:$port$path"
                else body.take(400)
            }
        }
    }

    Column(Modifier.fillMaxSize().background(P.bg)) {
        Row(
            Modifier
                .fillMaxWidth()
                .height(52.dp)
                .padding(horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                Icons.AutoMirrored.Filled.ArrowBack,
                contentDescription = "Back",
                tint = P.textM,
                modifier = Modifier
                    .size(44.dp)
                    .padding(11.dp)
                    .clickable(onClick = onBack),
            )
            Text("API Endpoints", color = P.text, fontSize = 17.sp, fontWeight = FontWeight.SemiBold)
        }
        Box(Modifier.fillMaxWidth().height(0.5.dp).background(P.border))

        Column(
            Modifier
                .fillMaxSize()
                .verticalScroll(rememberScrollState())
                .padding(20.dp),
        ) {
            // Status banner
            Row(
                Modifier
                    .fillMaxWidth()
                    .background(
                        (if (running) AppColors.green else AppColors.red).copy(alpha = 0.1f),
                        RoundedCornerShape(12.dp),
                    )
                    .border(
                        1.dp,
                        (if (running) AppColors.green else AppColors.red).copy(alpha = 0.3f),
                        RoundedCornerShape(12.dp),
                    )
                    .padding(16.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    if (running) Icons.Filled.CheckCircle else Icons.Filled.Error,
                    null,
                    tint = if (running) AppColors.green else AppColors.red,
                )
                Spacer(Modifier.width(12.dp))
                Column {
                    Text(
                        "Server Status: ${if (running) "Running" else "Stopped"}",
                        color = if (running) AppColors.green else AppColors.red,
                        fontSize = 14.sp,
                        fontWeight = FontWeight.Bold,
                    )
                    Text(
                        "http://127.0.0.1:${engine.port}/v1",
                        color = P.textM,
                        fontSize = 12.sp,
                        fontFamily = FontFamily.Monospace,
                    )
                }
            }

            if (engine.settingsRef.apiAllInterfaces) {
                Spacer(Modifier.height(12.dp))
                // Reachable addresses while bound to 0.0.0.0 (LAN / hotspot).
                val addresses = remember(running, engine.port) { LocalNetwork.addresses() }
                val hotspot = remember(running, engine.port) { LocalNetwork.hotspotAddress(ctx) }
                Text(
                    "Reachable from other devices",
                    color = P.textM,
                    fontSize = 11.sp,
                    fontWeight = FontWeight.SemiBold,
                )
                Spacer(Modifier.height(4.dp))
                if (addresses.isEmpty()) {
                    Text(
                        "No Wi-Fi or hotspot interface up.",
                        color = P.textD,
                        fontSize = 11.sp,
                    )
                } else {
                    addresses.forEach { a ->
                        Row(
                            Modifier.fillMaxWidth().padding(vertical = 2.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            if (hotspot?.ip == a.ip) {
                                Badge(text = "HOTSPOT", color = AppColors.green)
                                Spacer(Modifier.width(6.dp))
                            }
                            Text(
                                "http://${a.ip}:${engine.port}/v1",
                                color = P.text,
                                fontSize = 12.sp,
                                fontFamily = FontFamily.Monospace,
                            )
                        }
                    }
                }
            }

            Spacer(Modifier.height(16.dp))

            Text("Endpoints", color = P.textM, fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
            Spacer(Modifier.height(8.dp))

            listOf(
                "GET" to "/health",
                "GET" to "/v1/models",
                "GET" to "/v1/models/${engine.modelFile.ifBlank { "local" }}",
                "POST" to "/v1/chat/completions",
                "POST" to "/v1/completions",
                "POST" to "/v1/think",
                "POST" to "/v1/tools/run",
                "POST" to "/api/load",
                "POST" to "/api/unload",
                "GET" to "/api/state",
                "GET" to "/api/search?q=halo",
            ).forEach { (method, path) ->
                EndpointRow(
                    method = method,
                    path = path,
                    testing = testing == path,
                    enabled = running,
                    onTest = { test(path) },
                )
                Spacer(Modifier.height(8.dp))
            }

            if (result.isNotEmpty()) {
                Spacer(Modifier.height(4.dp))
                Column(
                    Modifier
                        .fillMaxWidth()
                        .background(P.bgPanel, RoundedCornerShape(10.dp))
                        .border(1.dp, P.border, RoundedCornerShape(10.dp))
                        .padding(12.dp),
                ) {
                    Text("Response", color = P.textM, fontSize = 11.sp, fontWeight = FontWeight.SemiBold)
                    Spacer(Modifier.height(6.dp))
                    Text(
                        result,
                        color = P.text,
                        fontSize = 11.sp,
                        fontFamily = FontFamily.Monospace,
                        lineHeight = 16.sp,
                    )
                }
            }

            Spacer(Modifier.height(20.dp))
            Text("Example (curl)", color = P.textM, fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
            Spacer(Modifier.height(8.dp))
            Text(
                "curl http://127.0.0.1:${engine.port}/v1/chat/completions \\\n" +
                    "  -H 'Authorization: Bearer ${engine.settingsRef.apiKey}' \\\n" +
                    "  -H 'Content-Type: application/json' \\\n" +
                    "  -d '{\"model\":\"${engine.modelFile.ifBlank { "local" }}\"," +
                    "\"messages\":[{\"role\":\"user\",\"content\":\"hi\"}],\"stream\":false}'",
                color = P.text,
                fontSize = 11.sp,
                fontFamily = FontFamily.Monospace,
                lineHeight = 16.sp,
                modifier = Modifier
                    .fillMaxWidth()
                    .background(P.bgInput, RoundedCornerShape(10.dp))
                    .border(1.dp, P.border, RoundedCornerShape(10.dp))
                    .padding(12.dp),
            )
            Spacer(Modifier.height(8.dp))
            Text(
                "Clients that insist on an API key: use \"local\".",
                color = P.textD,
                fontSize = 11.sp,
            )
            Spacer(Modifier.height(32.dp))
        }
    }
}

@Composable
private fun EndpointRow(
    method: String,
    path: String,
    testing: Boolean,
    enabled: Boolean,
    onTest: () -> Unit,
) {
    val methodColor = when (method) {
        "GET" -> AppColors.green
        "POST" -> AppColors.accentHi
        else -> P.textM
    }
    Row(
        Modifier
            .fillMaxWidth()
            .background(P.bgPanel, RoundedCornerShape(10.dp))
            .border(1.dp, P.border, RoundedCornerShape(10.dp))
            .padding(horizontal = 12.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            Modifier
                .background(methodColor.copy(alpha = 0.15f), RoundedCornerShape(4.dp))
                .padding(horizontal = 6.dp, vertical = 2.dp)
        ) {
            Text(method, color = methodColor, fontSize = 10.sp, fontWeight = FontWeight.Bold)
        }
        Spacer(Modifier.width(10.dp))
        Text(
            path,
            color = P.text,
            fontSize = 12.sp,
            fontFamily = FontFamily.Monospace,
            modifier = Modifier.weight(1f),
        )
        if (method == "GET" && (path == "/health" || path == "/v1/models")) {
            Box(
                Modifier
                    .background(
                        if (enabled) AppColors.accent.copy(alpha = 0.15f) else P.bgInput,
                        RoundedCornerShape(6.dp),
                    )
                    .clickable(enabled = enabled && !testing, onClick = onTest)
                    .padding(horizontal = 10.dp, vertical = 5.dp)
            ) {
                Text(
                    if (testing) "…" else "Test",
                    color = if (enabled) AppColors.accentHi else P.textD,
                    fontSize = 11.sp,
                    fontWeight = FontWeight.SemiBold,
                )
            }
        }
    }
}

/**
 * Logs screen, ported from `screens/logs_screen.dart`: the engine log tail
 * read from logcat via `Runtime.exec` (the app has no log file of its own —
 * the Rust side logs through `android_logger`).
 */
@Composable
fun LogsScreen(onBack: () -> Unit) {
    var lines by remember { mutableStateOf<List<String>>(emptyList()) }
    val scope = rememberCoroutineScope()

    fun refresh() {
        scope.launch {
            val out = runCatching {
                val p = Runtime.getRuntime().exec(
                    arrayOf("logcat", "-d", "-t", "300", "-s", "android-ai:V", "RustStdoutStderr:V")
                )
                p.inputStream.bufferedReader().readLines()
            }.getOrNull() ?: emptyList()
            lines = out.takeLast(300)
        }
    }

    androidx.compose.runtime.LaunchedEffect(Unit) { refresh() }

    Column(Modifier.fillMaxSize().background(P.bg)) {
        Row(
            Modifier
                .fillMaxWidth()
                .height(52.dp)
                .padding(horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                Icons.AutoMirrored.Filled.ArrowBack,
                contentDescription = "Back",
                tint = P.textM,
                modifier = Modifier
                    .size(44.dp)
                    .padding(11.dp)
                    .clickable(onClick = onBack),
            )
            Text("Logs", color = P.text, fontSize = 17.sp, fontWeight = FontWeight.SemiBold)
            Spacer(Modifier.weight(1f))
            Box(
                Modifier
                    .padding(end = 12.dp)
                    .background(AppColors.accent.copy(alpha = 0.15f), RoundedCornerShape(6.dp))
                    .clickable { refresh() }
                    .padding(horizontal = 10.dp, vertical = 5.dp)
            ) {
                Text("Refresh", color = AppColors.accentHi, fontSize = 11.sp, fontWeight = FontWeight.SemiBold)
            }
        }
        Box(Modifier.fillMaxWidth().height(0.5.dp).background(P.border))

        if (lines.isEmpty()) {
            Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                Text("No log lines yet.", color = P.textD, fontSize = 13.sp)
            }
        } else {
            Column(
                Modifier
                    .fillMaxSize()
                    .verticalScroll(rememberScrollState())
                    .padding(12.dp),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                lines.forEach { line ->
                    val color = when {
                        line.contains(" E ") -> AppColors.red
                        line.contains(" W ") -> AppColors.orange
                        else -> P.textM
                    }
                    Text(
                        line,
                        color = color,
                        fontSize = 10.sp,
                        fontFamily = FontFamily.Monospace,
                        lineHeight = 14.sp,
                    )
                }
            }
        }
    }
}

private data class ApiLogRow(
    val ts: Long,
    val client: String,
    val method: String,
    val path: String,
    val status: Int,
    val ok: Boolean,
    val ms: Long,
)

@Composable
fun ApiLogsTab(engine: EngineController, modifier: Modifier = Modifier) {
    var rows by remember { mutableStateOf<List<ApiLogRow>>(emptyList()) }
    val scope = rememberCoroutineScope()
    val fmt = remember { java.text.SimpleDateFormat("HH:mm:ss", java.util.Locale.getDefault()) }

    suspend fun fetch() {
        if (engine.port <= 0) return
        val j = withContext(Dispatchers.IO) { ChatClient.getJson(engine.port, "/api/logs") } ?: return
        val arr = j.optJSONArray("logs") ?: return
        rows = buildList {
            for (i in 0 until arr.length()) {
                val o = arr.optJSONObject(i) ?: continue
                add(
                    ApiLogRow(
                        ts = o.optLong("ts"),
                        client = o.optString("client", "local"),
                        method = o.optString("method", "GET"),
                        path = o.optString("path", "/"),
                        status = o.optInt("status", 0),
                        ok = o.optBoolean("ok", false),
                        ms = o.optLong("ms", 0),
                    )
                )
            }
        }
    }

    LaunchedEffect(engine.port) {
        while (true) {
            fetch()
            delay(3000)
        }
    }

    Column(modifier.fillMaxWidth().background(P.bg)) {
        Row(
            Modifier.fillMaxWidth().height(52.dp).padding(horizontal = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text("Logs API", color = P.text, fontSize = 17.sp, fontWeight = FontWeight.SemiBold)
            Spacer(Modifier.width(8.dp))
            Text("${rows.size}", color = P.textD, fontSize = 12.sp, fontFamily = FontFamily.Monospace)
            Spacer(Modifier.weight(1f))
            Box(
                Modifier
                    .background(AppColors.accent.copy(alpha = 0.15f), RoundedCornerShape(6.dp))
                    .clickable { scope.launch { fetch() } }
                    .padding(horizontal = 10.dp, vertical = 5.dp)
            ) {
                Text("Refresh", color = AppColors.accentHi, fontSize = 11.sp, fontWeight = FontWeight.SemiBold)
            }
            Spacer(Modifier.width(8.dp))
            Box(
                Modifier
                    .background(P.bgInput, RoundedCornerShape(6.dp))
                    .border(1.dp, P.border, RoundedCornerShape(6.dp))
                    .clickable {
                        scope.launch(Dispatchers.IO) {
                            ChatClient.postJson(engine.port, "/api/logs/clear", "{}")
                            fetch()
                        }
                    }
                    .padding(horizontal = 10.dp, vertical = 5.dp)
            ) {
                Text("Clear", color = P.textM, fontSize = 11.sp, fontWeight = FontWeight.SemiBold)
            }
        }
        Box(Modifier.fillMaxWidth().height(0.5.dp).background(P.border))

        if (rows.isEmpty()) {
            Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                Text(
                    "No API requests yet.",
                    color = P.textD,
                    fontSize = 13.sp,
                )
            }
        } else {
            Column(
                Modifier
                    .fillMaxSize()
                    .verticalScroll(rememberScrollState())
                    .padding(12.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                rows.forEach { r ->
                    val statusColor = if (r.ok) AppColors.green else AppColors.red
                    val methodColor = when (r.method) {
                        "GET" -> AppColors.green
                        "POST" -> AppColors.accentHi
                        else -> P.textM
                    }
                    Column(
                        Modifier
                            .fillMaxWidth()
                            .background(P.bgPanel, RoundedCornerShape(10.dp))
                            .border(1.dp, P.border, RoundedCornerShape(10.dp))
                            .padding(horizontal = 12.dp, vertical = 10.dp),
                    ) {
                        Row(
                            Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Box(
                                Modifier
                                    .background(methodColor.copy(alpha = 0.15f), RoundedCornerShape(4.dp))
                                    .padding(horizontal = 6.dp, vertical = 2.dp)
                            ) {
                                Text(r.method, color = methodColor, fontSize = 10.sp, fontWeight = FontWeight.Bold)
                            }
                            Spacer(Modifier.width(8.dp))
                            Text(
                                r.path,
                                color = P.text,
                                fontSize = 12.sp,
                                fontFamily = FontFamily.Monospace,
                                modifier = Modifier.weight(1f),
                            )
                            Box(
                                Modifier
                                    .background(statusColor.copy(alpha = 0.15f), RoundedCornerShape(4.dp))
                                    .padding(horizontal = 6.dp, vertical = 2.dp)
                            ) {
                                Text(
                                    "${r.status} ${if (r.ok) "OK" else "FAIL"}",
                                    color = statusColor,
                                    fontSize = 10.sp,
                                    fontWeight = FontWeight.Bold,
                                )
                            }
                        }
                        Spacer(Modifier.height(6.dp))
                        Row(
                            Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Text(
                                "from ${r.client}",
                                color = P.textM,
                                fontSize = 11.sp,
                                fontFamily = FontFamily.Monospace,
                            )
                            Text(
                                "${fmt.format(java.util.Date(r.ts * 1000))} • ${r.ms} ms",
                                color = P.textD,
                                fontSize = 11.sp,
                                fontFamily = FontFamily.Monospace,
                            )
                        }
                    }
                }
            }
        }
    }
}
