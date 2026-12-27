package dev.local.androidai

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.Settings

/**
 * Battery optimisation helpers, the Kotlin side of
 * `services/background_optimizer_service.dart` (which used
 * `disable_battery_optimization`).
 *
 * Android has no API to *disable* the optimiser for another app; the supported
 * path is the system dialog the user confirms:
 * `ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS` with the package URI. The
 * status check is `PowerManager.isIgnoringBatteryOptimizations(pkg)`.
 */
object BatteryOptimizer {

    fun isIgnoring(ctx: Context): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M) return true
        val pm = ctx.getSystemService(Context.POWER_SERVICE) as? PowerManager ?: return true
        return pm.isIgnoringBatteryOptimizations(ctx.packageName)
    }

    /** Opens the "ignore battery optimisation" dialog for this app. */
    fun requestIgnore(ctx: Context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M) return
        runCatching {
            ctx.startActivity(
                Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS)
                    .setData(Uri.parse("package:${ctx.packageName}"))
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            )
        }.onFailure {
            // Some ROMs lack that dialog; fall back to this app's details page.
            openDetails(ctx)
        }
    }

    /** App info → Battery, as a fallback when the direct dialog is missing. */
    fun openDetails(ctx: Context) {
        runCatching {
            ctx.startActivity(
                Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS)
                    .setData(Uri.fromParts("package", ctx.packageName, null))
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            )
        }
    }
}
