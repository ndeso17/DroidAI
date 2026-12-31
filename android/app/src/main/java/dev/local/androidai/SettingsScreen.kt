package dev.local.androidai

import android.content.Context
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
import androidx.compose.material.icons.filled.Article
import androidx.compose.material.icons.filled.Bolt
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.CleaningServices
import androidx.compose.material.icons.filled.DarkMode
import androidx.compose.material.icons.filled.DeleteForever
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.LightMode
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.runtime.Composable
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch

/**
 * Settings tab, ported section by section from
 * `screens/settings_screen.dart`:
 *
 * Appearance (Dark Mode) · Battery Optimization · Global System Prompt ·
 * Generation (temperature) · Hardware Configuration · Local API Server
 * (start/stop, port, all interfaces) · Tunnel (tailscale / cloudflare) ·
 * Storage · Danger Zone · About · Debugging.
 */
@Composable
fun SettingsTab(
    store: ChatStore,
    settings: AppSettings,
    engine: EngineController,
    models: ModelManager,
    onOpenEndpoints: () -> Unit,
    onOpenLogs: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    var showDeleteAll by remember { mutableStateOf(false) }
    var batteryIgnored by remember { mutableStateOf(BatteryOptimizer.isIgnoring(ctx)) }

    // The ignore-optimisations dialog is a separate Settings activity: re-read
    // the real state whenever this screen resumes (and poll briefly while the
    // user is still choosing, since the dialog does not return a result).
    LifecycleResumeEffect(Unit) {
        batteryIgnored = BatteryOptimizer.isIgnoring(ctx)
        onPauseOrDispose { }
    }
    LaunchedEffect(batteryIgnored) {
        while (!batteryIgnored) {
            kotlinx.coroutines.delay(1000)
            batteryIgnored = BatteryOptimizer.isIgnoring(ctx)
        }
    }

    Column(modifier.fillMaxWidth()) {
        Row(
            Modifier
                .fillMaxWidth()
                .height(52.dp)
                .background(P.bg)
                .padding(horizontal = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text("Settings", color = P.text, fontSize = 17.sp, fontWeight = FontWeight.SemiBold)
        }
        Box(Modifier.fillMaxWidth().height(0.5.dp).background(P.border))

        Column(
            Modifier
                .weight(1f)
                .verticalScroll(rememberScrollState())
                .padding(20.dp),
        ) {
            // ── Appearance ─────────────────────────────────────
            SectionHeader("Appearance")
            Card {
                Row(
                    Modifier.fillMaxWidth().padding(14.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(
                        if (settings.darkMode) Icons.Filled.DarkMode else Icons.Filled.LightMode,
                        null,
                        tint = P.textM,
                        modifier = Modifier.size(20.dp),
                    )
                    Spacer(Modifier.width(14.dp))
                    Column(Modifier.weight(1f)) {
                        Text("Dark Mode", color = P.text, fontSize = 14.sp)
                        Text(
                            if (settings.darkMode) "Using dark theme" else "Using light theme",
                            color = P.textD,
                            fontSize = 12.sp,
                        )
                    }
                    Switch(
                        checked = settings.darkMode,
                        onCheckedChange = { settings.darkMode = it; settings.save() },
                        colors = SwitchDefaults.colors(
                            checkedThumbColor = Color.White,
                            checkedTrackColor = AppColors.accent,
                        ),
                    )
                }
            }

            Spacer(Modifier.height(12.dp))
            Card {
                Row(
                    Modifier
                        .fillMaxWidth()
                        .clickable {
                            if (batteryIgnored) BatteryOptimizer.openDetails(ctx)
                            else {
                                BatteryOptimizer.requestIgnore(ctx)
                                batteryIgnored = BatteryOptimizer.isIgnoring(ctx)
                            }
                        }
                        .padding(14.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(Modifier.weight(1f)) {
                        Text("Battery Optimization", color = P.text, fontSize = 14.sp)
                        Text(
                            if (batteryIgnored) "Unrestricted — background work allowed"
                            else "Disable to prevent background killing",
                            color = P.textD,
                            fontSize = 12.sp,
                        )
                    }
                    Icon(
                        if (batteryIgnored) Icons.Filled.CheckCircle else Icons.Filled.Warning,
                        null,
                        tint = if (batteryIgnored) AppColors.green else AppColors.orange,
                        modifier = Modifier.size(20.dp),
                    )
                }
            }

            Spacer(Modifier.height(28.dp))
            // ── Global System Prompt ───────────────────────────
            SectionHeader("Global System Prompt")
            Text(
                "Applied to all new chats. Existing chats keep their own prompt.",
                color = P.textD,
                fontSize = 12.sp,
            )
            Spacer(Modifier.height(12.dp))
            TextField(
                value = settings.systemPrompt,
                onValueChange = { settings.systemPrompt = it; settings.save() },
                placeholder = {
                    Text("e.g. You are a helpful assistant…", color = P.textD, fontSize = 14.sp)
                },
                textStyle = androidx.compose.ui.text.TextStyle(color = P.text, fontSize = 14.sp, lineHeight = 21.sp),
                colors = TextFieldDefaults.colors(
                    focusedContainerColor = P.bgInput,
                    unfocusedContainerColor = P.bgInput,
                    focusedIndicatorColor = Color.Transparent,
                    unfocusedIndicatorColor = Color.Transparent,
                    cursorColor = AppColors.accent,
                ),
                shape = RoundedCornerShape(12.dp),
                maxLines = 4,
                modifier = Modifier.fillMaxWidth().border(1.dp, P.border, RoundedCornerShape(12.dp)),
            )
            Spacer(Modifier.height(8.dp))
            TextButton(onClick = { settings.systemPrompt = ""; settings.save() }) {
                Text("Clear", color = AppColors.accentHi, fontSize = 13.sp)
            }

            Spacer(Modifier.height(28.dp))
            // ── Generation ─────────────────────────────────────
            SectionHeader("Generation")
            Card {
                Column(Modifier.padding(14.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text("Temperature", color = P.text, fontSize = 14.sp, modifier = Modifier.weight(1f))
                        Text("%.2f".format(settings.temperature), color = P.text, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
                    }
                    Slider(
                        value = settings.temperature.toFloat(),
                        onValueChange = { settings.temperature = it.toDouble(); settings.save() },
                        valueRange = 0f..2f,
                        steps = 39,
                        colors = SliderDefaults.colors(
                            thumbColor = AppColors.accent,
                            activeTrackColor = AppColors.accent,
                            inactiveTrackColor = P.border,
                        ),
                    )
                    Text("Lower is more deterministic, higher is more creative.", color = P.textD, fontSize = 11.sp)
                }
            }

            Spacer(Modifier.height(28.dp))
            // ── Hardware Configuration ────────────────────────
            SectionHeader("Hardware Configuration")
            Spacer(Modifier.height(8.dp))
            HardwareCard(settings, engine)

            Spacer(Modifier.height(28.dp))
            // ── Combo Model (Coding Agent) ────────────────────
            SectionHeader("Combo Model (Coding Agent)")
            Text(
                "Auto load/unload models sequentially (max 1 in RAM), hold drafts, and combine results.",
                color = P.textD,
                fontSize = 12.sp,
            )
            Spacer(Modifier.height(12.dp))
            ComboModelCard(settings, models)

            Spacer(Modifier.height(28.dp))
            // ── Local API Server ──────────────────────────────
            SectionHeader("Local API Server")
            Text(
                "Expose the loaded model to OpenAI-compatible local clients.",
                color = P.textD,
                fontSize = 12.sp,
            )
            Spacer(Modifier.height(12.dp))
            LocalApiCard(settings, engine, store, scope, onOpenEndpoints)

            Spacer(Modifier.height(28.dp))
            // ── Tunnel ────────────────────────────────────────
            SectionHeader("Remote Access (zero trust)")
            Text(
                "Reach the local API from outside without opening a port: " +
                    "tailscale or a Cloudflare Zero Trust tunnel.",
                color = P.textD,
                fontSize = 12.sp,
            )
            Spacer(Modifier.height(12.dp))
            TunnelCard(settings, engine)

            Spacer(Modifier.height(28.dp))
            // ── Storage ───────────────────────────────────────
            SectionHeader("Storage")
            Card {
                Row(Modifier.fillMaxWidth().padding(14.dp), verticalAlignment = Alignment.CenterVertically) {
                    Icon(Icons.Filled.Folder, null, tint = P.textM, modifier = Modifier.size(20.dp))
                    Spacer(Modifier.width(12.dp))
                    Column(Modifier.weight(1f)) {
                        Text(
                            models.modelsDir.absolutePath,
                            color = P.text,
                            fontSize = 13.sp,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                        )
                        Text(
                            "%d model(s) · %.2f GB".format(models.downloaded.size, models.totalBytes() / (1024.0 * 1024.0 * 1024.0)),
                            color = P.textD,
                            fontSize = 11.sp,
                        )
                    }
                }
            }

            Spacer(Modifier.height(28.dp))
            // ── Danger Zone ───────────────────────────────────
            SectionHeader("Danger Zone")
            Spacer(Modifier.height(12.dp))
            DangerButton("Delete All Chats", Icons.Filled.DeleteForever, AppColors.red) {
                showDeleteAll = true
            }
            Spacer(Modifier.height(12.dp))
            DangerButton("Clear Temporary Cache", Icons.Filled.CleaningServices, P.text) {
                models.clearCache()
            }

            Spacer(Modifier.height(40.dp))
            // ── About ─────────────────────────────────────────
            Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
                Text("android-ai", color = P.textM, fontSize = 13.sp, fontWeight = FontWeight.Medium)
                Spacer(Modifier.height(4.dp))
                Text("Rust engine + llama.cpp", color = P.textD, fontSize = 11.sp)
            }

            Spacer(Modifier.height(28.dp))
            // ── Debugging ─────────────────────────────────────
            SectionHeader("Debugging")
            Spacer(Modifier.height(8.dp))
            Card {
                Row(
                    Modifier.fillMaxWidth().clickable(onClick = onOpenLogs).padding(14.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Box(
                        Modifier
                            .size(36.dp)
                            .background(AppColors.orange.copy(alpha = 0.12f), RoundedCornerShape(8.dp)),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(Icons.Filled.Article, null, tint = AppColors.orange, modifier = Modifier.size(18.dp))
                    }
                    Spacer(Modifier.width(12.dp))
                    Column(Modifier.weight(1f)) {
                        Text("App Logs", color = P.text, fontSize = 14.sp)
                        Text("Engine and request log from logcat", color = P.textD, fontSize = 11.sp)
                    }
                }
            }
            Spacer(Modifier.height(24.dp))
        }
    }

    if (showDeleteAll) {
        AlertDialog(
            onDismissRequest = { showDeleteAll = false },
            containerColor = P.bgPanel,
            title = { Text("Delete All Chats?", color = P.text) },
            text = { Text("This cannot be undone.", color = P.textM) },
            confirmButton = {
                TextButton(onClick = {
                    store.deleteAll()
                    showDeleteAll = false
                }) { Text("Delete All", color = AppColors.red, fontWeight = FontWeight.SemiBold) }
            },
            dismissButton = {
                TextButton(onClick = { showDeleteAll = false }) { Text("Cancel", color = P.textD) }
            },
        )
    }
}

/* ───────────────────────── sections ───────────────────────── */

@Composable
private fun SectionHeader(text: String) {
    Text(text, color = P.textM, fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
}

@Composable
private fun Card(content: @Composable () -> Unit) {
    Column(
        Modifier
            .fillMaxWidth()
            .background(P.bgPanel, RoundedCornerShape(12.dp))
            .border(1.dp, P.border, RoundedCornerShape(12.dp)),
    ) { content() }
}

@Composable
private fun DangerButton(label: String, icon: androidx.compose.ui.graphics.vector.ImageVector, tint: Color, onClick: () -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .border(1.dp, if (tint == AppColors.red) AppColors.red else P.border, RoundedCornerShape(12.dp))
            .clickable(onClick = onClick)
            .padding(vertical = 14.dp),
        horizontalArrangement = Arrangement.Center,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(icon, null, tint = tint, modifier = Modifier.size(18.dp))
        Spacer(Modifier.width(8.dp))
        Text(label, color = tint, fontSize = 14.sp, fontWeight = FontWeight.Medium)
    }
}

/** Hardware Configuration: auto-detect + manual backend / GPU layers. */
@Composable
private fun HardwareCard(settings: AppSettings, engine: EngineController) {
    val cores = engine.cores.coerceAtLeast(1)
    val auto = remember(cores) { settings.autoBackend(cores) }
    var showManual by remember { mutableStateOf(false) }

    Card {
        Column(Modifier.padding(14.dp)) {
            Text("Detected device", color = P.textM, fontSize = 11.sp)
            Spacer(Modifier.height(4.dp))
            Text(
                "$cores cores · ${engine.usableMb} MB usable RAM",
                color = P.text,
                fontSize = 13.sp,
            )
            Spacer(Modifier.height(12.dp))

            Row(
                Modifier
                    .fillMaxWidth()
                    .background(AppColors.accent, RoundedCornerShape(8.dp))
                    .clickable {
                        settings.backendType = auto.first
                        settings.gpuLayers = auto.second
                        settings.save()
                    }
                    .padding(vertical = 12.dp),
                horizontalArrangement = Arrangement.Center,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Icons.Filled.Bolt, null, tint = Color.White, modifier = Modifier.size(16.dp))
                Spacer(Modifier.width(6.dp))
                Text("Auto Configure", color = Color.White, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
            }
            Spacer(Modifier.height(6.dp))
            Row(
                Modifier
                    .fillMaxWidth()
                    .background(AppColors.accent.copy(alpha = 0.08f), RoundedCornerShape(8.dp))
                    .padding(8.dp),
                verticalAlignment = Alignment.Top,
            ) {
                Icon(Icons.Filled.Warning, null, tint = AppColors.accent, modifier = Modifier.size(14.dp))
                Spacer(Modifier.width(8.dp))
                Text(
                    "Backend ${auto.first} · ${auto.second} GPU layers recommended for $cores cores " +
                        "(this build is CPU-only, so the backend is informational).",
                    color = P.textM,
                    fontSize = 11.sp,
                )
            }

            Spacer(Modifier.height(16.dp))
            Row(
                Modifier.fillMaxWidth().clickable { showManual = !showManual },
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    if (showManual) Icons.Filled.Warning else Icons.Filled.Warning,
                    null,
                    tint = P.textM,
                    modifier = Modifier.size(18.dp),
                )
                Spacer(Modifier.width(4.dp))
                Text("Manual Override", color = P.textM, fontSize = 13.sp, fontWeight = FontWeight.Medium)
            }

            if (showManual) {
                Spacer(Modifier.height(12.dp))
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    listOf("cpu" to "CPU", "vulkan" to "Vulkan", "opencl" to "OpenCL").forEach { (value, label) ->
                        val selected = settings.backendType == value
                        Box(
                            Modifier
                                .weight(1f)
                                .background(
                                    if (selected) AppColors.accent else P.bgInput,
                                    RoundedCornerShape(8.dp),
                                )
                                .border(1.dp, if (selected) AppColors.accent else P.border, RoundedCornerShape(8.dp))
                                .clickable { settings.backendType = value; settings.save() }
                                .padding(vertical = 10.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            Text(
                                label,
                                color = if (selected) Color.White else P.text,
                                fontSize = 12.sp,
                                fontWeight = if (selected) FontWeight.Bold else FontWeight.Normal,
                            )
                        }
                    }
                }
                Spacer(Modifier.height(16.dp))
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("GPU Layers", color = P.text, fontSize = 14.sp, modifier = Modifier.weight(1f))
                    Box(
                        Modifier
                            .background(P.bgInput, RoundedCornerShape(8.dp))
                            .padding(horizontal = 12.dp, vertical = 6.dp)
                    ) {
                        Text(settings.gpuLayers.toString(), color = P.text, fontWeight = FontWeight.Bold, fontSize = 13.sp)
                    }
                }
                Slider(
                    value = settings.gpuLayers.toFloat(),
                    onValueChange = { settings.gpuLayers = it.toInt(); settings.save() },
                    valueRange = 0f..99f,
                    enabled = settings.backendType != "cpu",
                    colors = SliderDefaults.colors(
                        thumbColor = AppColors.accent,
                        activeTrackColor = AppColors.accent,
                        inactiveTrackColor = P.border,
                    ),
                )
                Text(
                    "If the app crashes when loading a model, reduce GPU layers or switch to CPU. " +
                        "Reload the model after changing settings.",
                    color = P.textD,
                    fontSize = 11.sp,
                )
                Spacer(Modifier.height(16.dp))
                // Context size + threads: these actually change what the Rust
                // engine was started with (0 = auto from device RAM/cores).
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("Context size", color = P.text, fontSize = 14.sp, modifier = Modifier.weight(1f))
                    listOf(0, 2048, 4096, 8192).forEach { v ->
                        val selected = settings.ctxSize == v
                        Box(
                            Modifier
                                .padding(start = 6.dp)
                                .background(
                                    if (selected) AppColors.accent else P.bgInput,
                                    RoundedCornerShape(6.dp),
                                )
                                .clickable { settings.ctxSize = v; settings.save() }
                                .padding(horizontal = 8.dp, vertical = 4.dp),
                        ) {
                            Text(
                                if (v == 0) "auto" else v.toString(),
                                color = if (selected) Color.White else P.textM,
                                fontSize = 11.sp,
                            )
                        }
                    }
                }
                Spacer(Modifier.height(8.dp))
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("Threads", color = P.text, fontSize = 14.sp, modifier = Modifier.weight(1f))
                    listOf(0, 2, 4, 6).forEach { v ->
                        val selected = settings.threads == v
                        Box(
                            Modifier
                                .padding(start = 6.dp)
                                .background(
                                    if (selected) AppColors.accent else P.bgInput,
                                    RoundedCornerShape(6.dp),
                                )
                                .clickable { settings.threads = v; settings.save() }
                                .padding(horizontal = 8.dp, vertical = 4.dp),
                        ) {
                            Text(
                                if (v == 0) "auto" else v.toString(),
                                color = if (selected) Color.White else P.textM,
                                fontSize = 11.sp,
                            )
                        }
                    }
                }
                Spacer(Modifier.height(6.dp))
                Text(
                    "Changing context or threads restarts the engine on the next start.",
                    color = P.textD,
                    fontSize = 11.sp,
                )
            }
        }
    }
}

/** Local API Server: start/stop, status chip, port, all-interfaces switch. */
@Composable
private fun LocalApiCard(
    settings: AppSettings,
    engine: EngineController,
    store: ChatStore,
    scope: kotlinx.coroutines.CoroutineScope,
    onOpenEndpoints: () -> Unit,
) {
    val ctx = LocalContext.current
    var portText by remember { mutableStateOf(settings.apiPort.toString()) }
    val running = engine.running
    val ready = engine.loaded
    val statusText = when {
        engine.starting -> "Starting"
        running && ready && engine.busy -> "Busy"
        running && ready -> "Running"
        running -> "No model loaded"
        else -> "Stopped"
    }
    val statusColor = when {
        running && ready -> AppColors.green
        running -> AppColors.orange
        else -> P.textD
    }

    Card {
        Column(Modifier.padding(16.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                StatusChip(statusText, statusColor)
                Spacer(Modifier.width(10.dp))
                Text(
                    "127.0.0.1:${engine.port}/v1",
                    color = P.text,
                    fontSize = 13.sp,
                    fontWeight = FontWeight.Medium,
                )
            }
            Spacer(Modifier.height(12.dp))

            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("All interfaces (LAN / hotspot)", color = P.text, fontSize = 13.sp, modifier = Modifier.weight(1f))
                Switch(
                    checked = settings.apiAllInterfaces,
                    onCheckedChange = {
                        settings.apiAllInterfaces = it
                        settings.save()
                        engine.start(scope)
                    },
                    colors = SwitchDefaults.colors(
                        checkedThumbColor = Color.White,
                        checkedTrackColor = AppColors.accent,
                    ),
                )
            }
            if (settings.apiAllInterfaces) {
                Row(
                    Modifier
                        .fillMaxWidth()
                        .background(AppColors.orange.copy(alpha = 0.1f), RoundedCornerShape(8.dp))
                        .padding(8.dp),
                    verticalAlignment = Alignment.Top,
                ) {
                    Icon(Icons.Filled.Warning, null, tint = AppColors.orange, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(8.dp))
                    Text(
                        "Anyone on your network can access your loaded model. " +
                            "A client joined to this phone's hotspot can use the hotspot address below — no tunnel needed.",
                        color = P.text,
                        fontSize = 11.sp,
                    )
                }
                Spacer(Modifier.height(8.dp))
                // The actual reachable URLs, refreshed when the switch flips.
                val addresses = remember(settings.apiAllInterfaces, engine.port) {
                    if (settings.apiAllInterfaces) LocalNetwork.addresses() else emptyList()
                }
                val hotspot = remember(settings.apiAllInterfaces, engine.port) {
                    if (settings.apiAllInterfaces) LocalNetwork.hotspotAddress(ctx) else null
                }
                if (addresses.isEmpty()) {
                    Text(
                        "No Wi-Fi or hotspot interface up — enable hotspot or Wi-Fi first.",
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
                            } else if (a.iface.lowercase().startsWith("wlan")) {
                                Badge(text = "WIFI", color = AppColors.accentHi)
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
                    if (hotspot == null) {
                        Spacer(Modifier.height(4.dp))
                        Text(
                            "Hotspot not up: turn on Hotspot and the phone's address appears here.",
                            color = P.textD,
                            fontSize = 11.sp,
                        )
                    }
                }
            }
            Spacer(Modifier.height(12.dp))

            val clip = LocalClipboardManager.current
            var keyCopied by remember { mutableStateOf(false) }
            Text("API Key", color = P.textM, fontSize = 11.sp, fontWeight = FontWeight.SemiBold)
            Spacer(Modifier.height(6.dp))
            Row(
                Modifier
                    .fillMaxWidth()
                    .background(P.bgInput, RoundedCornerShape(8.dp))
                    .border(1.dp, P.border, RoundedCornerShape(8.dp))
                    .padding(horizontal = 10.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    settings.apiKey,
                    color = P.text,
                    fontSize = 11.sp,
                    fontFamily = FontFamily.Monospace,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Spacer(Modifier.width(8.dp))
                Box(
                    Modifier
                        .background(
                            if (keyCopied) AppColors.green.copy(alpha = 0.2f) else AppColors.accent.copy(alpha = 0.15f),
                            RoundedCornerShape(6.dp),
                        )
                        .clickable {
                            clip.setText(AnnotatedString(settings.apiKey))
                            keyCopied = true
                        }
                        .padding(horizontal = 10.dp, vertical = 5.dp),
                ) {
                    Text(
                        if (keyCopied) "Copied" else "Copy",
                        color = if (keyCopied) AppColors.green else AppColors.accentHi,
                        fontSize = 11.sp,
                        fontWeight = FontWeight.SemiBold,
                    )
                }
                Spacer(Modifier.width(6.dp))
                Box(
                    Modifier
                        .background(P.bgPanel, RoundedCornerShape(6.dp))
                        .border(1.dp, P.border, RoundedCornerShape(6.dp))
                        .clickable {
                            settings.regenerateApiKey()
                            keyCopied = false
                            if (engine.running) engine.start(scope)
                        }
                        .padding(horizontal = 8.dp, vertical = 5.dp),
                ) {
                    Text("New", color = P.textM, fontSize = 11.sp, fontWeight = FontWeight.SemiBold)
                }
            }
            Spacer(Modifier.height(4.dp))
            Text(
                "Use header: Authorization: Bearer <key>",
                color = P.textD,
                fontSize = 10.sp,
                fontFamily = FontFamily.Monospace,
            )
            Spacer(Modifier.height(12.dp))

            TextField(
                value = portText,
                onValueChange = { portText = it.filter(Char::isDigit) },
                label = { Text("Port", color = P.textM, fontSize = 12.sp) },
                singleLine = true,
                textStyle = androidx.compose.ui.text.TextStyle(color = P.text, fontSize = 13.sp),
                colors = TextFieldDefaults.colors(
                    focusedContainerColor = P.bgInput,
                    unfocusedContainerColor = P.bgInput,
                    focusedIndicatorColor = Color.Transparent,
                    unfocusedIndicatorColor = Color.Transparent,
                    cursorColor = AppColors.accent,
                ),
                shape = RoundedCornerShape(8.dp),
                keyboardOptions = androidx.compose.foundation.text.KeyboardOptions(keyboardType = KeyboardType.Number),
                modifier = Modifier.fillMaxWidth().border(1.dp, P.border, RoundedCornerShape(8.dp)),
            )
            Spacer(Modifier.height(4.dp))
            Text(
                "Use the API key above in clients that connect to this server.",
                color = P.textD,
                fontSize = 11.sp,
            )
            Spacer(Modifier.height(12.dp))

            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(
                    Modifier
                        .weight(1f)
                        .background(
                            if (running) AppColors.red.copy(alpha = 0.15f) else AppColors.accent,
                            RoundedCornerShape(8.dp),
                        )
                        .clickable {
                            if (running) {
                                engine.stop(scope)
                            } else {
                                val p = portText.toIntOrNull()
                                if (p != null && p in 1024..65535) {
                                    settings.apiPort = p
                                    settings.save()
                                }
                                engine.start(scope)
                            }
                        }
                        .padding(vertical = 12.dp),
                    horizontalArrangement = Arrangement.Center,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        if (running) "Stop Server" else "Start Server",
                        color = if (running) AppColors.red else Color.White,
                        fontSize = 13.sp,
                        fontWeight = FontWeight.SemiBold,
                    )
                }
                Row(
                    Modifier
                        .background(P.bgInput, RoundedCornerShape(8.dp))
                        .border(1.dp, P.border, RoundedCornerShape(8.dp))
                        .clickable(onClick = onOpenEndpoints)
                        .padding(horizontal = 14.dp, vertical = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text("Endpoints", color = P.text, fontSize = 13.sp)
                }
            }
        }
    }
}

/**
 * Remote access through tailscale or a Cloudflare Zero Trust tunnel.
 *
 * The phone cannot open an inbound port on a carrier network, so the two
 * supported paths are:
 *  - tailscale: `tailscale up --advertise-tags=tag:ai` on the phone (the app
 *    shows the `tailscale cert`/`tailscale status` hints);
 *  - cloudflare: `cloudflared tunnel --url http://127.0.0.1:<port>`, with the
 *    Access policy (zero trust) configured in the Cloudflare dashboard.
 * The app records which one is in use plus the public hostname/token so the
 * UI can show the reachable URL; the tunnel process itself runs outside the
 * app (Termux / a server), which is how both tools work on Android.
 */
@Composable
private fun ComboModelCard(settings: AppSettings, models: ModelManager) {
    val downloaded = models.downloaded
    val selected = settings.comboModelList().toMutableList()
    Card {
        Column(Modifier.padding(14.dp)) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text("Auto Switch & Combo", color = P.text, fontSize = 13.sp, fontWeight = FontWeight.Medium)
                    Text(
                        "Load → draft → hold → unload → combine",
                        color = P.textD,
                        fontSize = 11.sp,
                    )
                }
                Switch(
                    checked = settings.comboEnabled,
                    onCheckedChange = {
                        settings.comboEnabled = it
                        settings.save()
                    },
                    colors = SwitchDefaults.colors(
                        checkedThumbColor = Color.White,
                        checkedTrackColor = AppColors.accent,
                    ),
                )
            }

            Spacer(Modifier.height(10.dp))
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text("Hold Result Before Sending", color = P.text, fontSize = 13.sp)
                    Text(
                        "Wait for final answer before displaying",
                        color = P.textD,
                        fontSize = 11.sp,
                    )
                }
                Switch(
                    checked = settings.comboHoldResult,
                    onCheckedChange = {
                        settings.comboHoldResult = it
                        settings.save()
                    },
                    colors = SwitchDefaults.colors(
                        checkedThumbColor = Color.White,
                        checkedTrackColor = AppColors.accent,
                    ),
                )
            }

            Spacer(Modifier.height(10.dp))
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text("Unload After Response", color = P.text, fontSize = 13.sp)
                    Text(
                        "Free RAM immediately after each reply",
                        color = P.textD,
                        fontSize = 11.sp,
                    )
                }
                Switch(
                    checked = settings.comboUnloadAfter,
                    onCheckedChange = {
                        settings.comboUnloadAfter = it
                        settings.save()
                    },
                    colors = SwitchDefaults.colors(
                        checkedThumbColor = Color.White,
                        checkedTrackColor = AppColors.accent,
                    ),
                )
            }

            Spacer(Modifier.height(12.dp))
            if (downloaded.size < 2) {
                Row(
                    Modifier
                        .fillMaxWidth()
                        .background(AppColors.orange.copy(alpha = 0.1f), RoundedCornerShape(8.dp))
                        .padding(8.dp),
                    verticalAlignment = Alignment.Top,
                ) {
                    Icon(Icons.Filled.Warning, null, tint = AppColors.orange, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(8.dp))
                    Text(
                        "${downloaded.size} model installed. Runs as single_hold with RAM guard until a 2nd .gguf model is downloaded.",
                        color = P.textM,
                        fontSize = 11.sp,
                    )
                }
            } else {
                Text(
                    "Combo Models (empty = auto all, max 3)",
                    color = P.textM,
                    fontSize = 11.sp,
                    fontWeight = FontWeight.SemiBold,
                )
                Spacer(Modifier.height(6.dp))
                downloaded.forEach { file ->
                    val on = selected.contains(file)
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .padding(vertical = 2.dp)
                            .background(
                                if (on) AppColors.accent.copy(alpha = 0.15f) else P.bgInput,
                                RoundedCornerShape(8.dp),
                            )
                            .border(
                                1.dp,
                                if (on) AppColors.accent else P.border,
                                RoundedCornerShape(8.dp),
                            )
                            .clickable {
                                val next = selected.toMutableList()
                                if (on) next.remove(file) else next.add(file)
                                settings.comboModels = next.joinToString(",")
                                settings.save()
                            }
                            .padding(horizontal = 10.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            file,
                            color = if (on) P.text else P.textM,
                            fontSize = 11.sp,
                            fontFamily = FontFamily.Monospace,
                            modifier = Modifier.weight(1f),
                        )
                        if (on) {
                            Text(
                                "#${selected.indexOf(file) + 1}",
                                color = AppColors.accentHi,
                                fontSize = 11.sp,
                                fontWeight = FontWeight.Bold,
                            )
                        }
                    }
                }
                Spacer(Modifier.height(10.dp))
                Text(
                    "Combiner Model (synthesizes held drafts)",
                    color = P.textM,
                    fontSize = 11.sp,
                    fontWeight = FontWeight.SemiBold,
                )
                Spacer(Modifier.height(6.dp))
                (listOf("" to "Auto (last model)") + downloaded.map { it to it }).forEach { (value, label) ->
                    val active = settings.comboCombiner == value
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .padding(vertical = 2.dp)
                            .background(
                                if (active) AppColors.green.copy(alpha = 0.12f) else P.bgInput,
                                RoundedCornerShape(8.dp),
                            )
                            .border(
                                1.dp,
                                if (active) AppColors.green else P.border,
                                RoundedCornerShape(8.dp),
                            )
                            .clickable {
                                settings.comboCombiner = value
                                settings.save()
                            }
                            .padding(horizontal = 10.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            label,
                            color = if (active) P.text else P.textM,
                            fontSize = 11.sp,
                            fontFamily = if (value.isEmpty()) FontFamily.Default else FontFamily.Monospace,
                        )
                    }
                }
            }
            Spacer(Modifier.height(10.dp))
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text("Orchestrator (Plan → Draft → Verify → Synth)", color = P.text, fontSize = 13.sp, fontWeight = FontWeight.Medium)
                    Text(
                        "Explicit roles across the combo, still one model in RAM",
                        color = P.textD,
                        fontSize = 11.sp,
                    )
                }
                Switch(
                    checked = settings.orchestraEnabled,
                    onCheckedChange = {
                        settings.orchestraEnabled = it
                        settings.save()
                    },
                    colors = SwitchDefaults.colors(
                        checkedThumbColor = Color.White,
                        checkedTrackColor = AppColors.accent,
                    ),
                )
            }
            Spacer(Modifier.height(8.dp))
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text("Orchestrator Lite", color = P.text, fontSize = 13.sp)
                    Text(
                        "Skip plan/verify passes: draft + synth only (faster)",
                        color = P.textD,
                        fontSize = 11.sp,
                    )
                }
                Switch(
                    checked = settings.orchestraLite,
                    onCheckedChange = {
                        settings.orchestraLite = it
                        settings.save()
                    },
                    colors = SwitchDefaults.colors(
                        checkedThumbColor = Color.White,
                        checkedTrackColor = AppColors.accent,
                    ),
                )
            }
            Spacer(Modifier.height(8.dp))
            Text(
                "API clients can also send \"model\": \"combo\", \"orchestra\": true, \"hold_result\": true, \"unload_after\": true.",
                color = P.textD,
                fontSize = 11.sp,
                fontFamily = FontFamily.Monospace,
            )
        }
    }
}

@Composable
private fun TunnelCard(settings: AppSettings, engine: EngineController) {
    Card {
        Column(Modifier.padding(14.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                listOf("off" to "Off", "tailscale" to "Tailscale", "cloudflare" to "Cloudflare").forEach { (value, label) ->
                    val selected = settings.tunnelMode == value
                    Box(
                        Modifier
                            .weight(1f)
                            .background(
                                if (selected) AppColors.accent else P.bgInput,
                                RoundedCornerShape(8.dp),
                            )
                            .border(1.dp, if (selected) AppColors.accent else P.border, RoundedCornerShape(8.dp))
                            .clickable { settings.tunnelMode = value; settings.save() }
                            .padding(vertical = 10.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            label,
                            color = if (selected) Color.White else P.text,
                            fontSize = 12.sp,
                            fontWeight = if (selected) FontWeight.Bold else FontWeight.Normal,
                        )
                    }
                }
            }

            when (settings.tunnelMode) {
                "tailscale" -> {
                    Spacer(Modifier.height(12.dp))
                    Text(
                        "1. Install Tailscale on the phone and sign in.\n" +
                            "2. Let the phone bind all interfaces (switch above).\n" +
                            "3. Reach it at http://<tailscale-ip>:${engine.port}/v1.\n" +
                            "Zero trust: set an ACL so only your tailnet can reach it " +
                            "(tailscale.com/kb/1018/acls).",
                        color = P.textM,
                        fontSize = 12.sp,
                        lineHeight = 18.sp,
                    )
                }
                "cloudflare" -> {
                    Spacer(Modifier.height(12.dp))
                    Text(
                        "Run in Termux:\n" +
                            "  pkg install cloudflared\n" +
                            "  cloudflared tunnel --url http://127.0.0.1:${engine.port}\n" +
                            "Zero trust: create a Cloudflare Access application for the " +
                            "tunnel hostname with a policy (email/OTP) so only allowed " +
                            "users reach the API.",
                        color = P.textM,
                        fontSize = 12.sp,
                        lineHeight = 18.sp,
                    )
                    Spacer(Modifier.height(8.dp))
                    TextField(
                        value = settings.tunnelUrl,
                        onValueChange = { settings.tunnelUrl = it; settings.save() },
                        placeholder = { Text("https://your-host.trycloudflare.com", color = P.textD, fontSize = 12.sp) },
                        singleLine = true,
                        textStyle = androidx.compose.ui.text.TextStyle(color = P.text, fontSize = 12.sp, fontFamily = FontFamily.Monospace),
                        colors = TextFieldDefaults.colors(
                            focusedContainerColor = P.bgInput,
                            unfocusedContainerColor = P.bgInput,
                            focusedIndicatorColor = Color.Transparent,
                            unfocusedIndicatorColor = Color.Transparent,
                            cursorColor = AppColors.accent,
                        ),
                        shape = RoundedCornerShape(8.dp),
                        modifier = Modifier.fillMaxWidth().border(1.dp, P.border, RoundedCornerShape(8.dp)),
                    )
                }
            }
            if (settings.tunnelMode != "off") {
                Spacer(Modifier.height(8.dp))
                Row(
                    Modifier
                        .fillMaxWidth()
                        .background(AppColors.accent.copy(alpha = 0.08f), RoundedCornerShape(8.dp))
                        .padding(8.dp),
                    verticalAlignment = Alignment.Top,
                ) {
                    Icon(Icons.Filled.Warning, null, tint = AppColors.accent, modifier = Modifier.size(14.dp))
                    Spacer(Modifier.width(8.dp))
                    Text(
                        "Tunnel points at 127.0.0.1:${engine.port}. Clients on the phone's hotspot/Wi-Fi don't need a tunnel: enable \"All interfaces (LAN / hotspot)\" and use the address shown there.",
                        color = P.textM,
                        fontSize = 11.sp,
                    )
                }
            }
        }
    }
}

@Composable
private fun StatusChip(text: String, color: Color) {
    Box(
        Modifier
            .background(color.copy(alpha = 0.12f), RoundedCornerShape(8.dp))
            .border(1.dp, color.copy(alpha = 0.35f), RoundedCornerShape(8.dp))
            .padding(horizontal = 10.dp, vertical = 5.dp)
    ) {
        Text(text, color = color, fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
    }
}
