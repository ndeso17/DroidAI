package dev.local.androidai

import android.content.Intent
import android.net.Uri
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.FileUpload
import androidx.compose.material.icons.filled.FolderOpen
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Widgets
import androidx.compose.material3.Icon
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import kotlinx.coroutines.CoroutineScope

private enum class ModelFilter(val label: String) {
    All("All"),
    Downloaded("Downloaded"),
    Uncensored("Uncensored"),
}

/**
 * Models tab, ported from `screens/model_library_screen.dart`: top bar with a
 * refresh button, filter chips, and one [ModelCard] per catalog entry.
 */
@Composable
fun ModelsTab(
    models: ModelManager,
    engine: EngineController,
    settings: AppSettings,
    scope: CoroutineScope,
    onOpenSettings: () -> Unit,
    modifier: Modifier = Modifier,
) {
    var filter by remember { mutableStateOf(ModelFilter.All) }
    val ctx = LocalContext.current
    // Import: system file picker, no storage permission needed. The picked
    // .gguf is copied into the app model dir by ModelManager.
    val importLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenDocument()
    ) { uri -> if (uri != null) models.importModel(scope, uri) }
    val allFilesGranted = EngineFiles.hasAllFilesAccess()
    // Coming back from the all-files-access settings screen (or the file
    // picker) rescans, so /sdcard/AI models appear without a manual refresh.
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { models.scanDownloaded() }
    // ModelManager mutates plain fields, so read the snapshot state that
    // changes with it: a recomposition is only triggered by a state read.
    val downloaded = models.downloaded.toList()
    val active = models.active.toMap()
    // Hardware guard: a model whose minRamGb is above the device's usable RAM
    // is hidden from the catalog so a tap cannot OOM the engine. The device's
    // usable RAM comes from RustBridge.status() (engine.usableMb), refreshed
    // by the poll in App(); 0 means "not probed yet" -> no filtering.
    val usableGb = engine.usableMb / 1024.0
    val fits: (ModelInfo) -> Boolean = { m -> usableGb <= 0.0 || m.minRamGb <= 0.0 || m.minRamGb <= usableGb }
    val hidden = models.catalog.count { !fits(it) }

    // Downloaded files that are not in the catalog (e.g. a model pushed with
    // adb) still deserve a card: Load / Unload / Delete must work on them too.
    // Downloaded entries come first so the active model is at the top.
    val everything = models.catalog.filter(fits) + downloaded
        .filter { fn -> models.catalog.none { it.filename == fn } }
        .map { fn -> ModelInfo("local:$fn", fn.removeSuffix(".gguf"), fn, "", 0.0, 0.0, "CUSTOM", "", "", false) }
    val isDownloaded: (ModelInfo) -> Boolean = { downloaded.contains(it.filename) }
    val list = when (filter) {
        ModelFilter.All -> everything
        ModelFilter.Downloaded -> everything.filter(isDownloaded)
        ModelFilter.Uncensored -> everything.filter { it.isUncensored }
    }.sortedWith(compareByDescending<ModelInfo> { isDownloaded(it) }.thenBy { it.name })

    Column(modifier.fillMaxWidth()) {
        // Top bar (52 dp, matches the chat top bar)
        Row(
            Modifier
                .fillMaxWidth()
                .height(52.dp)
                .background(P.bg)
                .padding(horizontal = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text("Models", color = P.text, fontSize = 17.sp, fontWeight = FontWeight.SemiBold)
            Spacer(Modifier.weight(1f))
            Box(
                Modifier
                    .size(36.dp)
                    .background(P.bgInput, RoundedCornerShape(8.dp))
                    .clickable { models.scanDownloaded() },
                contentAlignment = Alignment.Center,
            ) {
                Icon(Icons.Filled.Refresh, "Refresh", tint = P.textM, modifier = Modifier.size(18.dp))
            }
        }
        Box(Modifier.fillMaxWidth().height(0.5.dp).background(P.border))

        // Filter chips
        LazyRow(
            Modifier.height(48.dp),
            contentPadding = PaddingValues(horizontal = 12.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            items(ModelFilter.entries.toList()) { f ->
                val selected = f == filter
                Box(
                    Modifier
                        .background(
                            if (selected) AppColors.accent else P.bgInput,
                            RoundedCornerShape(16.dp),
                        )
                        .border(
                            1.dp,
                            if (selected) AppColors.accent else P.border,
                            RoundedCornerShape(16.dp),
                        )
                        .clickable { filter = f }
                        .padding(horizontal = 14.dp, vertical = 6.dp),
                ) {
                    Text(
                        f.label,
                        color = if (selected) androidx.compose.ui.graphics.Color.White else P.textM,
                        fontSize = 12.sp,
                        fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                    )
                }
            }
        }

        // Import a .gguf from anywhere, or grant access to shared model
        // folders (/sdcard/AI, /sdcard/Download) so models already there
        // load in place without copying into Android/data.
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Box(
                Modifier
                    .weight(1f)
                    .background(AppColors.accent, RoundedCornerShape(10.dp))
                    .clickable { importLauncher.launch(arrayOf("*/*")) }
                    .padding(vertical = 10.dp),
                contentAlignment = Alignment.Center,
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Icon(Icons.Filled.FileUpload, null, tint = androidx.compose.ui.graphics.Color.White, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(6.dp))
                    Text("Import model", color = androidx.compose.ui.graphics.Color.White, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
                }
            }
            Box(
                Modifier
                    .weight(1f)
                    .background(P.bgInput, RoundedCornerShape(10.dp))
                    .border(1.dp, P.border, RoundedCornerShape(10.dp))
                    .clickable {
                        if (allFilesGranted) {
                            models.scanDownloaded()
                        } else {
                            runCatching {
                                ctx.startActivity(
                                    Intent(
                                        Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION,
                                        Uri.parse("package:" + ctx.packageName),
                                    )
                                )
                            }.onFailure {
                                runCatching {
                                    ctx.startActivity(Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION))
                                }
                            }
                        }
                    }
                    .padding(vertical = 10.dp),
                contentAlignment = Alignment.Center,
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Icon(Icons.Filled.FolderOpen, null, tint = P.textM, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(6.dp))
                    Text(
                        if (allFilesGranted) "Pindai folder AI" else "Folder AI (/sdcard/AI)",
                        color = P.textM, fontSize = 13.sp, fontWeight = FontWeight.SemiBold,
                    )
                }
            }
        }
        // Copy finished downloads/imports into /sdcard/AI so they are visible
        // outside the app; needs the all-files grant (scoped storage otherwise
        // keeps them in Android/data).
        Row(
            Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 2.dp)
                .background(P.bgInput, RoundedCornerShape(10.dp))
                .padding(horizontal = 12.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(Modifier.weight(1f)) {
                Text("Simpan ke /sdcard/AI", color = P.text, fontSize = 13.sp, fontWeight = FontWeight.Medium)
                Text(
                    if (allFilesGranted) "Model selesai download dipindahkan ke folder AI"
                    else "Butuh akses folder AI (izinkan dulu)",
                    color = P.textD, fontSize = 11.sp,
                )
            }
            Switch(
                checked = settings.modelsSharedDir,
                onCheckedChange = {
                    settings.modelsSharedDir = it
                    settings.save()
                },
                colors = SwitchDefaults.colors(
                    checkedThumbColor = androidx.compose.ui.graphics.Color.White,
                    checkedTrackColor = AppColors.accent,
                ),
            )
        }
        val imp = models.importState
        if (imp != null && (imp.active || imp.error.isNotEmpty())) {
            Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp)) {
                Text(
                    if (imp.active) "Mengimpor ${models.importName}… ${imp.downloadedStr} / ${imp.totalStr} (${imp.speedStr})"
                    else "Import gagal: ${imp.error}",
                    color = if (imp.active) P.textM else AppColors.red,
                    fontSize = 12.sp,
                )
                if (imp.active && imp.totalBytes > 0) {
                    Spacer(Modifier.height(4.dp))
                    Box(Modifier.fillMaxWidth().height(4.dp).background(P.bgInput, RoundedCornerShape(2.dp))) {
                        Box(
                            Modifier
                                .fillMaxWidth((imp.percent / 100.0).toFloat().coerceIn(0f, 1f))
                                .height(4.dp)
                                .background(AppColors.accent, RoundedCornerShape(2.dp))
                        )
                    }
                }
            }
        }
        if (models.importError.isNotEmpty()) {
            Text(
                models.importError,
                color = AppColors.orange,
                fontSize = 12.sp,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
            )
        }

        if (models.catalog.isEmpty()) {
            Column(
                Modifier.fillMaxSize(),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.Center,
            ) {
                Icon(Icons.Filled.Widgets, null, tint = P.textD, modifier = Modifier.size(48.dp))
                Spacer(Modifier.height(16.dp))
                Text("No models in catalog.", color = P.textD, fontSize = 14.sp)
            }
            return@Column
        }

        LazyColumn(
            Modifier.weight(1f),
            contentPadding = PaddingValues(16.dp),
        ) {
            items(list, key = { it.id }) { m ->
                ModelCard(
                    model = m,
                    isDownloaded = isDownloaded(m),
                    download = active[m.filename],
                    isLoaded = engine.loaded && engine.modelFile == m.filename,
                    isLoading = engine.loading == m.filename,
                    onDownload = { models.download(scope, m) },
                    onCancelDownload = { models.cancelDownload(m) },
                    onLoad = { engine.loadModel(scope, m.filename) },
                    onUnload = { engine.unloadModel(scope) },
                    onDelete = { models.delete(m.filename) },
                )
            }
            item {
                Spacer(Modifier.height(8.dp))
                if (hidden > 0 && usableGb > 0.0) {
                    Text(
                        "%d model(s) hidden: needs more than %.1f GB usable RAM on this device.".format(hidden, usableGb),
                        color = AppColors.orange,
                        fontSize = 11.sp,
                        textAlign = TextAlign.Start,
                    )
                    Spacer(Modifier.height(6.dp))
                }
                Text(
                    if (settings.modelsSharedDir && allFilesGranted)
                        "Model hasil download dan import dipindahkan ke /sdcard/AI setelah selesai."
                    else
                        "Model hasil download dan import masuk ke ${models.modelsDir.absolutePath}. " +
                            "Model di /sdcard/AI dan /sdcard/Download juga terbaca kalau akses folder AI diizinkan, " +
                            "dan dimuat langsung dari sana tanpa disalin.",
                    color = P.textD,
                    fontSize = 11.sp,
                    textAlign = TextAlign.Start,
                )
            }
        }
    }
}
