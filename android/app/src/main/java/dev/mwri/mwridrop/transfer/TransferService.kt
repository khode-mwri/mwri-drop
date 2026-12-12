package dev.mwri.mwridrop.transfer

import android.app.Notification
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.util.Log
import androidx.core.app.NotificationCompat
import dev.mwri.mwridrop.MainActivity
import dev.mwri.mwridrop.MwriDropApp
import dev.mwri.mwridrop.R
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch

/**
 * Keeps a transfer alive while the screen is off.
 *
 * Declared with `foregroundServiceType="dataSync"`, which is the correct type
 * for user-initiated file movement. The service is started with
 * `startForeground` immediately, so Android does not kill it as a background
 * service, and it holds a [WifiSession] for exactly the duration of the
 * transfer.
 *
 * The Wi-Fi lock is released in `finally`, so it is dropped on success, on
 * failure and on cancellation — including when the user stops the transfer
 * from the notification.
 */
class TransferService : Service() {

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var job: Job? = null
    private var wifiSession: WifiSession? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_START_SEND -> {
                startInForeground(getString(R.string.notif_preparing))
                val address = intent.getStringExtra(EXTRA_ADDRESS).orEmpty()
                val code = intent.getStringExtra(EXTRA_CODE).orEmpty()
                val uris = intent.getStringArrayListExtra(EXTRA_URIS).orEmpty()
                launchTransfer { sendAll(address, code, uris) }
            }

            ACTION_START_RECEIVE -> {
                startInForeground(getString(R.string.notif_preparing))
                val port = intent.getIntExtra(EXTRA_PORT, DEFAULT_PORT)
                val code = intent.getStringExtra(EXTRA_CODE).orEmpty()
                launchTransfer { receive(port, code) }
            }

            ACTION_CANCEL -> {
                job?.cancel()
                stopSelf()
            }

            else -> stopSelf()
        }

        // START_NOT_STICKY: if the process dies, resuming must be an explicit
        // user action, because the sidecar manifest is on disk and a silent
        // restart could surprise the user.
        return START_NOT_STICKY
    }

    private fun launchTransfer(block: suspend () -> Unit) {
        job?.cancel()
        wifiSession = WifiSession(this).also { it.acquire() }
        job = scope.launch {
            try {
                block()
            } catch (e: kotlinx.coroutines.CancellationException) {
                Log.i(TAG, "transfer cancelled")
                throw e
            } catch (e: Exception) {
                Log.e(TAG, "transfer failed", e)
                notify("Transfer failed: ${e.message}")
            } finally {
                // Always released: success, failure and cancellation alike.
                wifiSession?.release()
                wifiSession = null
                stopForegroundCompat()
                stopSelf()
            }
        }
    }

    private suspend fun sendAll(address: String, code: String, uris: List<String>) {
        TransferEngine.send(this, address, code, uris) { done, total ->
            notify(progressText(done, total))
        }
    }

    private suspend fun receive(port: Int, code: String) {
        TransferEngine.receive(this, port, code) { done, total ->
            notify(progressText(done, total))
        }
    }

    // ------------------------------------------------------------- notification

    private fun startInForeground(text: String) {
        val notification = buildNotification(text)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(
                NOTIFICATION_ID,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
            )
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }
    }

    private fun stopForegroundCompat() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            stopForeground(STOP_FOREGROUND_REMOVE)
        } else {
            @Suppress("DEPRECATION")
            stopForeground(true)
        }
    }

    private fun notify(text: String) {
        val manager = getSystemService(NOTIFICATION_SERVICE) as android.app.NotificationManager
        manager.notify(NOTIFICATION_ID, buildNotification(text))
    }

    private fun buildNotification(text: String): Notification {
        val open = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val cancel = PendingIntent.getService(
            this,
            1,
            Intent(this, TransferService::class.java).setAction(ACTION_CANCEL),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )

        return NotificationCompat.Builder(this, MwriDropApp.CHANNEL_ID)
            .setSmallIcon(android.R.drawable.stat_sys_upload)
            .setContentTitle(getString(R.string.notif_title))
            .setContentText(text)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setContentIntent(open)
            .addAction(android.R.drawable.ic_menu_close_clear_cancel, "Stop", cancel)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .build()
    }

    private fun progressText(done: Long, total: Long): String =
        if (total > 0) {
            "%s / %s".format(humanBytes(done), humanBytes(total))
        } else {
            humanBytes(done)
        }

    private fun humanBytes(n: Long): String {
        if (n < 1024) return "$n B"
        val units = arrayOf("KiB", "MiB", "GiB", "TiB")
        var v = n.toDouble() / 1024.0
        var i = 0
        while (v >= 1024.0 && i < units.size - 1) {
            v /= 1024.0
            i++
        }
        return "%.1f %s".format(v, units[i])
    }

    override fun onDestroy() {
        wifiSession?.release()
        wifiSession = null
        scope.cancel()
        super.onDestroy()
    }

    companion object {
        private const val TAG = "TransferService"
        const val NOTIFICATION_ID = 1001
        const val DEFAULT_PORT = 47820

        const val ACTION_START_SEND = "dev.mwri.mwridrop.START_SEND"
        const val ACTION_START_RECEIVE = "dev.mwri.mwridrop.START_RECEIVE"
        const val ACTION_CANCEL = "dev.mwri.mwridrop.CANCEL"

        const val EXTRA_ADDRESS = "address"
        const val EXTRA_CODE = "code"
        const val EXTRA_URIS = "uris"
        const val EXTRA_PORT = "port"

        fun startSend(
            context: Context,
            address: String,
            code: String,
            uris: List<String>,
        ) {
            val intent = Intent(context, TransferService::class.java).apply {
                action = ACTION_START_SEND
                putExtra(EXTRA_ADDRESS, address)
                putExtra(EXTRA_CODE, code)
                putStringArrayListExtra(EXTRA_URIS, ArrayList(uris))
            }
            start(context, intent)
        }

        fun startReceive(context: Context, port: Int, code: String) {
            val intent = Intent(context, TransferService::class.java).apply {
                action = ACTION_START_RECEIVE
                putExtra(EXTRA_PORT, port)
                putExtra(EXTRA_CODE, code)
            }
            start(context, intent)
        }

        private fun start(context: Context, intent: Intent) {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                context.startForegroundService(intent)
            } else {
                context.startService(intent)
            }
        }
    }
}
