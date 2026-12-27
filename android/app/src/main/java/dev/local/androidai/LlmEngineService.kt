package dev.local.androidai

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.util.Log

/**
 * Keeps the Rust engine alive while the app is not in front.
 *
 * Why this exists: on Motorola, `moto_freezer` suspends a cached background
 * app — including its Rust inference thread. A foreground service is the
 * supported way to tell Android the app is doing work the user asked for, so
 * generation continues when the screen turns off or the user switches apps.
 * (No `settings put global cached_apps_freezer disabled` hack needed.)
 *
 * The engine is started with the values from `AppSettings` (port, host,
 * context, threads), so the Settings screen and the engine agree.
 */
class LlmEngineService : Service() {

    companion object {
        private const val TAG = "android-ai"
        private const val CHANNEL = "engine"
        private const val NOTIF_ID = 1
        const val PORT = 20128

        @Volatile
        var running = false
            private set

        @Volatile
        var port: Int = PORT
            private set

        /** Restart the engine with fresh settings (port/host/ctx/threads). */
        fun restart(ctx: android.content.Context) {
            ctx.startService(Intent(ctx, LlmEngineService::class.java).setAction(ACTION_RESTART))
        }

        const val ACTION_RESTART = "dev.local.androidai.RESTART_ENGINE"
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        createChannel()
        val notif = buildNotification("starting…")
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(NOTIF_ID, notif, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
        } else {
            startForeground(NOTIF_ID, notif)
        }
        bootEngine()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_RESTART) {
            bootEngine()
        }
        // If the system killed us, restart and bring the engine back up.
        return START_STICKY
    }

    private fun bootEngine() {
        val settings = AppSettings(this)
        Thread {
            // Restart = stop the old listener first so the new port/host binds.
            runCatching { RustBridge.stopEngine() }
            val model = if (settings.selectedModel.isNotBlank()) {
                val f = java.io.File(EngineFiles.modelsDir(this), settings.selectedModel)
                if (f.isFile) f.absolutePath else null
            } else {
                EngineFiles.findModel(this)?.absolutePath
            }
            val p = RustBridge.startEngine(
                modelPath = model,
                port = settings.apiPort,
                bindAll = settings.apiAllInterfaces,
                ctx = settings.ctxSize,
                threads = settings.threads,
                apiKey = settings.apiKey,
            )
            running = p > 0
            if (p > 0) port = p
            Log.i(TAG, "engine start -> port $p model=$model bindAll=${settings.apiAllInterfaces}")
            updateNotification(
                if (running) "running on ${if (settings.apiAllInterfaces) "0.0.0.0" else "127.0.0.1"}:$p"
                else "failed to start"
            )
        }.start()
    }

    private fun createChannel() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        val nm = getSystemService(NotificationManager::class.java) ?: return
        if (nm.getNotificationChannel(CHANNEL) == null) {
            nm.createNotificationChannel(
                NotificationChannel(
                    CHANNEL,
                    "Local LLM Engine",
                    NotificationManager.IMPORTANCE_LOW,
                ).apply { description = "Keeps inference alive in the background" }
            )
        }
    }

    private fun buildNotification(text: String): Notification {
        val open = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val b = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            Notification.Builder(this, CHANNEL)
        } else {
            @Suppress("DEPRECATION")
            Notification.Builder(this)
        }
        return b
            .setContentTitle("Local LLM Engine Running")
            .setContentText(text)
            .setSmallIcon(android.R.drawable.stat_sys_download_done)
            .setContentIntent(open)
            .setOngoing(true)
            .build()
    }

    private fun updateNotification(text: String) {
        val nm = getSystemService(NotificationManager::class.java) ?: return
        nm.notify(NOTIF_ID, buildNotification(text))
    }

    override fun onDestroy() {
        Log.i(TAG, "service destroy; stopping engine")
        RustBridge.stopEngine()
        running = false
        super.onDestroy()
    }
}
