package dev.local.androidai

import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp

/**
 * Design tokens ported 1:1 from Uncensored Local AI's `theme/app_colors.dart`
 * (itself ported from FastChatUI.html `:root`). Keeping the names makes it
 * obvious which token a widget uses.
 */
object AppColors {
    // common
    val accent = Color(0xFF6366F1)
    val accentDim = Color(0xFF4F46E5)
    val accentHi = Color(0xFF818CF8)
    val green = Color(0xFF3FB950)
    val red = Color(0xFFF85149)
    val orange = Color(0xFFE3B341)

    // label colours (model_card.dart's _labelBadge)
    val uncensored = Color(0xFFEF4444)
    val standard = Color(0xFF06B6D4)
    val custom = Color(0xFF22C55E)

    // dark theme
    val darkBg = Color(0xFF0D1117)
    val darkBgPanel = Color(0xFF161B22)
    val darkBgInput = Color(0xFF1C2128)
    val darkBgMsgAi = Color(0xFF161B22)
    val darkBgHover = Color(0xFF1C2128)
    val darkBorder = Color(0xFF30363D)
    val darkBorderFaint = Color(0xFF21262D)
    val darkText = Color(0xFFE6EDF3)
    val darkTextM = Color(0xFF8B949E)
    val darkTextD = Color(0xFF484F58)

    // light theme
    val lightBg = Color(0xFFFFFFFF)
    val lightBgPanel = Color(0xFFF7F7F8)
    val lightBgInput = Color(0xFFFFFFFF)
    val lightBgMsgAi = Color(0xFFF7F7F8)
    val lightBgHover = Color(0xFFE5E7EB)
    val lightBorder = Color(0xFFE5E7EB)
    val lightText = Color(0xFF0F172A)
    val lightTextM = Color(0xFF475569)
    val lightTextD = Color(0xFF94A3B8)

    val accentGradient = Brush.linearGradient(listOf(accent, Color(0xFF8B5CF6)))

    // code blocks, same as the ChatBubble markdown theme
    val codeBlockBg = Color(0xFF1E1E2E)
    val codeFg = Color(0xFFE6EDF3)
}

/**
 * The colour set currently in use, chosen by the Dark Mode switch in Settings.
 * Fields mirror the `context.bg / context.text / ...` extensions in
 * `theme/app_colors.dart`.
 */
data class Palette(
    val bg: Color,
    val bgPanel: Color,
    val bgInput: Color,
    val bgMsgAi: Color,
    val bgHover: Color,
    val border: Color,
    val borderFaint: Color,
    val text: Color,
    val textM: Color,
    val textD: Color,
    val dark: Boolean,
) {
    companion object {
        val Dark = Palette(
            bg = AppColors.darkBg,
            bgPanel = AppColors.darkBgPanel,
            bgInput = AppColors.darkBgInput,
            bgMsgAi = AppColors.darkBgMsgAi,
            bgHover = AppColors.darkBgHover,
            border = AppColors.darkBorder,
            borderFaint = AppColors.darkBorderFaint,
            text = AppColors.darkText,
            textM = AppColors.darkTextM,
            textD = AppColors.darkTextD,
            dark = true,
        )
        val Light = Palette(
            bg = AppColors.lightBg,
            bgPanel = AppColors.lightBgPanel,
            bgInput = AppColors.lightBgInput,
            bgMsgAi = AppColors.lightBgMsgAi,
            bgHover = AppColors.lightBgHover,
            border = AppColors.lightBorder,
            borderFaint = Color(0xFFF3F4F6),
            text = AppColors.lightText,
            textM = AppColors.lightTextM,
            textD = AppColors.lightTextD,
            dark = false,
        )
    }
}

val LocalPalette = compositionLocalOf { Palette.Dark }

/** Short accessor: `P.text`, `P.bgPanel`, … */
val P: Palette
    @Composable get() = LocalPalette.current

/**
 * Non-composable equivalent, for the few screens that read a colour from a
 * `remember`/lambda. Recomposition still happens because [LocalPalette] is read
 * inside the composable that uses it.
 */
fun palette(dark: Boolean): Palette = if (dark) Palette.Dark else Palette.Light

/** Rounded-rect radii used across the reference UI. */
object Shapes {
    val small = RoundedCornerShape(8.dp)
    val medium = RoundedCornerShape(10.dp)
    val large = RoundedCornerShape(16.dp)
    val pill = RoundedCornerShape(24.dp)
}
