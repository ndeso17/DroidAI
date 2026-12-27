package dev.local.androidai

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
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Widgets
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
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
    scope: CoroutineScope,
    onOpenSettings: () -> Unit,
    modifier: Modifier = Modifier,
) {
    var filter by remember { mutableStateOf(ModelFilter.All) }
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
                    "Models download from HuggingFace into ${models.modelsDir.absolutePath}. " +
                        "Tap Settings → Local API Server to change how the engine is exposed.",
                    color = P.textD,
                    fontSize = 11.sp,
                    textAlign = TextAlign.Start,
                )
            }
        }
    }
}
