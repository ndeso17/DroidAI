package dev.local.androidai

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Eject
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.RemoveCircleOutline
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/**
 * One model row, ported from `widgets/model_card.dart`: badge row, size/RAM
 * facts, download progress with speed/ETA, and the action button (Download /
 * Load / Unload / Delete).
 */
@Composable
fun ModelCard(
    model: ModelInfo,
    isDownloaded: Boolean,
    download: DownloadState?,
    isLoaded: Boolean,
    isLoading: Boolean,
    onDownload: () -> Unit,
    onCancelDownload: () -> Unit,
    onLoad: () -> Unit,
    onUnload: () -> Unit,
    onDelete: () -> Unit,
) {
    val loadedTint = AppColors.accent.copy(alpha = 0.05f)
    val borderColor = when {
        isLoaded -> AppColors.accent.copy(alpha = 0.5f)
        isLoading -> AppColors.orange.copy(alpha = 0.5f)
        download != null -> AppColors.orange.copy(alpha = 0.4f)
        else -> P.border
    }

    Column(
        Modifier
            .fillMaxWidth()
            .padding(bottom = 12.dp)
            .background(if (isLoaded) loadedTint else P.bgPanel, RoundedCornerShape(12.dp))
            .border(1.dp, borderColor, RoundedCornerShape(12.dp))
            .padding(16.dp),
    ) {
        // Header badges
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Badge(
                text = model.label,
                color = if (model.isUncensored) AppColors.uncensored else AppColors.standard,
            )
            if (model.badge.isNotEmpty()) Badge(text = model.badge, color = AppColors.accentHi, tint = AppColors.accent.copy(alpha = 0.15f))
            if (isLoaded) Badge(text = "LOADED", color = AppColors.green)
            if (isLoading) Badge(text = "LOADING", color = AppColors.orange)
        }

        Spacer(Modifier.height(10.dp))
        Text(
            model.name,
            color = P.text,
            fontSize = 15.sp,
            fontWeight = FontWeight.SemiBold,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Spacer(Modifier.height(4.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            if (model.sizeGb > 0) Text("%.1f GB".format(model.sizeGb), color = P.textM, fontSize = 12.sp)
            if (model.minRamGb > 0) Text("min %.0f GB RAM".format(model.minRamGb), color = P.textD, fontSize = 12.sp)
            Text(model.filename, color = P.textD, fontSize = 11.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }

        if (download != null) {
            Spacer(Modifier.height(12.dp))
            LinearProgressIndicator(
                progress = { (download.percent / 100.0).toFloat().coerceIn(0f, 1f) },
                color = AppColors.accent,
                trackColor = P.border,
                modifier = Modifier.fillMaxWidth().height(4.dp),
            )
            Spacer(Modifier.height(8.dp))
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("%.1f%%".format(download.percent), color = AppColors.accentHi, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
                Spacer(Modifier.width(12.dp))
                Text("⚡ ${download.speedStr}", color = AppColors.accentHi, fontSize = 11.sp)
                Spacer(Modifier.weight(1f))
                Row(
                    Modifier.clickable(onClick = onCancelDownload).padding(4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(Icons.Filled.Close, null, tint = AppColors.red, modifier = Modifier.size(14.dp))
                    Spacer(Modifier.width(2.dp))
                    Text("Cancel", color = AppColors.red, fontSize = 11.sp)
                }
            }
            Spacer(Modifier.height(4.dp))
            Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Text("${download.downloadedStr} / ${download.totalStr}", color = P.textM, fontSize = 11.sp)
                Text("${download.remainingStr} left", color = P.textD, fontSize = 11.sp)
                if (download.speedBps > 0) Text("ETA: ${download.etaStr}", color = P.textD, fontSize = 11.sp)
            }
        }

        Spacer(Modifier.height(14.dp))

        Row(verticalAlignment = Alignment.CenterVertically) {
            when {
                download != null -> Unit
                !isDownloaded -> ActionButton(
                    label = "Download (${model.sizeGb} GB)",
                    icon = Icons.Filled.Download,
                    bg = AppColors.accent,
                    fg = Color.White,
                    onClick = onDownload,
                    modifier = Modifier.weight(1f),
                )
                isLoaded -> {
                    ActionButton(
                        label = "Unload",
                        icon = Icons.Filled.Eject,
                        bg = AppColors.orange.copy(alpha = 0.15f),
                        fg = AppColors.orange,
                        onClick = onUnload,
                        modifier = Modifier.weight(1f),
                    )
                    Spacer(Modifier.width(8.dp))
                    IconButton(Icons.Filled.Delete, "Delete", AppColors.red, onDelete)
                }
                else -> {
                    ActionButton(
                        label = "Load",
                        icon = Icons.Filled.PlayArrow,
                        bg = AppColors.accent,
                        fg = Color.White,
                        onClick = onLoad,
                        modifier = Modifier.weight(1f),
                    )
                    Spacer(Modifier.width(8.dp))
                    IconButton(Icons.Filled.Delete, "Delete", AppColors.red, onDelete)
                }
            }
            if (isDownloaded && !isLoaded && !isLoading && download == null) {
                Spacer(Modifier.width(4.dp))
                Icon(
                    Icons.Filled.CheckCircle,
                    contentDescription = "Downloaded",
                    tint = AppColors.green,
                    modifier = Modifier.size(18.dp),
                )
            }
        }
    }
}

@Composable
private fun IconButton(icon: androidx.compose.ui.graphics.vector.ImageVector, desc: String, tint: Color, onClick: () -> Unit) {
    Box(
        Modifier
            .size(36.dp)
            .background(P.bgInput, RoundedCornerShape(8.dp))
            .clickable(onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Icon(icon, desc, tint = tint, modifier = Modifier.size(18.dp))
    }
}

@Composable
private fun ActionButton(
    label: String,
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    bg: Color,
    fg: Color,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Row(
        modifier
            .background(bg, RoundedCornerShape(8.dp))
            .clickable(onClick = onClick)
            .padding(vertical = 10.dp),
        horizontalArrangement = Arrangement.Center,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(icon, null, tint = fg, modifier = Modifier.size(16.dp))
        Spacer(Modifier.width(6.dp))
        Text(label, color = fg, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
    }
}

@Composable
fun Badge(text: String, color: Color, tint: Color? = null) {
    Box(
        Modifier
            .background(tint ?: color.copy(alpha = 0.15f), RoundedCornerShape(4.dp))
            .padding(horizontal = 8.dp, vertical = 3.dp)
    ) {
        Text(text, color = color, fontSize = 10.sp, fontWeight = FontWeight.Bold)
    }
}
