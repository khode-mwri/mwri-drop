package dev.mwri.mwridrop.transfer

import android.app.Notification
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import android.util.Log
import androidx.core.app.NotificationCompat
import dev.mwri.mwridrop.MainActivity
import dev.mwri.mwridrop.MwriDropApp
import dev.mwri.mwridrop.R
import dev.mwri.mwridrop.i18n.AppLanguage
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import java.util.Locale

/**
 * Keeps a transfer alive while the screen is off.
 *
 * Declared with `foregroundServiceType="dataSync"`, which is the correct type
 * for user-initiated file movement. The service is started with
 * `startForeground` immediately, so Android does not kill it as a background
 * service, and it holds a [WifiSession] plus a partial wake lock for exactly the
 * duration of the transfer.
 *
 * A `dataSync` foreground service keeps the *process* alive but does not keep the
 * CPU awake, so the wake lock is what actually makes a long screen-off transfer
 * work. It is acquired with a bounded timeout (see [WAKE_LOCK_TIMEOUT_MS]) so a
 * wedged transfer cannot hold the CPU for ever.
 *
 * The Wi-Fi lock and the wake lock are released in `finally`, so they are
 * dropped on success, failure and cancellation — including when the user stops
 * the transfer from the notification — and again defensively in [onDestroy].
 *
 * State transitions are broadcast (package-scoped, see [ACTION_STATE]) because
 * the activity has no other way to learn that a transfer ended.
 *
 * Everything this service shows the user — the notification title, its progress
 * line, the action label, the failure notice and the channel's own name — is
 * resolved through [AppLanguage], because a service has no Compose tree to
 * override and would otherwise stay in whatever language the process started in.
 */
class TransferService : Service() {

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var job: Job? = null
    private var wifiSession: WifiSession? = null
    private var wakeLock: PowerManager.WakeLock? = null
    private var inForeground = false

    /** True while sending, false while receiving. Picks the title and the
     *  auto-mirrored direction icon; see the drawable comments. */
    private var sending = false

    /** Cached result of [strings], plus the language it was built for: progress
     *  updates arrive every 400 ms and each one needs a translated sentence. */
    private var stringsFor: String? = null
    private var stringsContext: Context? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_START_SEND -> {
                sending = true
                startInForeground(strings().getString(R.string.notif_preparing))
                val address = intent.getStringExtra(EXTRA_ADDRESS).orEmpty()
                val code = intent.getStringExtra(EXTRA_CODE).orEmpty()
                val uris = intent.getStringArrayListExtra(EXTRA_URIS).orEmpty()
                launchTransfer { sendAll(address, code, uris) }
            }

            ACTION_START_RECEIVE -> {
                sending = false
                startInForeground(strings().getString(R.string.notif_preparing))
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
        wakeLock = acquireWakeLock()
        job = scope.launch {
            try {
                broadcastState(STATE_RUNNING)
                block()
                broadcastState(STATE_DONE)
            } catch (e: kotlinx.coroutines.CancellationException) {
                Log.i(TAG, "transfer cancelled")
                broadcastState(STATE_CANCELLED)
                throw e
            } catch (e: Exception) {
                Log.e(TAG, "transfer failed", e)
                // `stopForegroundCompat` removes the progress notification, so the
                // reason has to be posted as a separate notification afterwards.
                // Posting to the same id would be undone by that removal, which is
                // why the terminal notification has an id of its own.
                broadcastState(STATE_FAILED)
                stopForegroundCompat()
                notifyTerminal(e.message ?: e.javaClass.simpleName)
            } finally {
                // Always released: success, failure and cancellation alike.
                releaseWakeLock()
                wifiSession?.release()
                wifiSession = null
                // Idempotent, so the failure path above can have stopped the
                // foreground notification already; this must not remove the
                // terminal notification posted in between (different id).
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

    // ----------------------------------------------------------- cpu wake lock

    /**
     * Take a `PARTIAL_WAKE_LOCK` for the duration of the transfer.
     *
     * Bounded on purpose: `acquire(timeout)` lets the system drop a lock that a
     * wedged transfer forgot, and two hours is comfortably longer than any
     * screen-off transfer this app is meant to survive.
     */
    private fun acquireWakeLock(): PowerManager.WakeLock? {
        val power = getSystemService(PowerManager::class.java) ?: return null
        return runCatching {
            power.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, WAKE_LOCK_TAG).apply {
                setReferenceCounted(false)
                acquire(WAKE_LOCK_TIMEOUT_MS)
            }
        }.onFailure {
            Log.w(TAG, "could not acquire the wake lock: ${it.message}")
        }.getOrNull()
    }

    private fun releaseWakeLock() {
        wakeLock?.let { lock -> runCatching { if (lock.isHeld) lock.release() } }
        wakeLock = null
    }

    // --------------------------------------------------------------- broadcast

    /** Package-scoped, so only this app's own receiver can see it. */
    private fun broadcastState(state: String) {
        runCatching {
            sendBroadcast(
                Intent(ACTION_STATE)
                    .setPackage(packageName)
                    .putExtra(EXTRA_STATE, state),
            )
        }.onFailure { Log.w(TAG, "could not broadcast $state: ${it.message}") }
    }

    // ------------------------------------------------------------- notification

    private fun startInForeground(text: String) {
        // The channel's name and description were written when the process
        // started, possibly in the other language. Re-creating the channel
        // updates exactly those two fields (the rest of a channel is immutable),
        // which is what lets a language switch reach Settings → Notifications.
        MwriDropApp.ensureTransferChannel(this)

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
        inForeground = true
    }

    /**
     * Idempotent: `STOP_FOREGROUND_REMOVE` also removes the notification with
     * [NOTIFICATION_ID], and the failure path calls this before posting the
     * terminal notification, then `finally` calls it again.
     */
    private fun stopForegroundCompat() {
        if (!inForeground) return
        inForeground = false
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

    /**
     * Resources pinned to the language in force.
     *
     * A service has no Compose tree to override, so it looks the language up for
     * itself; the result is cached per language, so switching language while a
     * transfer runs is still picked up by the next notification.
     */
    private fun strings(): Context {
        val tag = AppLanguage.tag(this)
        val cached = stringsContext
        if (cached != null && stringsFor == tag) return cached
        return AppLanguage.localized(this, tag).also {
            stringsFor = tag
            stringsContext = it
        }
    }

    /**
     * The record of how a transfer ended: dismissible, auto-cancel, and under an
     * id the foreground lifecycle cannot remove.
     */
    private fun notifyTerminal(text: String) {
        val open = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )

        // The detail is an exception message from the core and stays as it is;
        // the sentence around it is translated.
        val strings = strings()
        val body = strings.getString(R.string.notif_failed_body, text)

        val notification = NotificationCompat.Builder(this, MwriDropApp.CHANNEL_ID)
            .setSmallIcon(android.R.drawable.stat_notify_error)
            .setContentTitle(strings.getString(R.string.notif_failed_title))
            .setContentText(body)
            .setStyle(NotificationCompat.BigTextStyle().bigText(body))
            .setOngoing(false)
            .setAutoCancel(true)
            .setContentIntent(open)
            .build()

        runCatching {
            val manager = getSystemService(NOTIFICATION_SERVICE) as android.app.NotificationManager
            manager.notify(TERMINAL_NOTIFICATION_ID, notification)
        }.onFailure { Log.w(TAG, "could not post the failure notification: ${it.message}") }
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

        // Resolved per notification, so a language chosen while a transfer is
        // running is picked up by the next progress update rather than at the
        // next process start.
        val strings = strings()

        return NotificationCompat.Builder(this, MwriDropApp.CHANNEL_ID)
            // Both drawables are autoMirrored: the arrow points the way the text
            // runs, so the pair still means send/receive in Persian.
            .setSmallIcon(if (sending) R.drawable.ic_notif_send else R.drawable.ic_notif_receive)
            .setContentTitle(
                strings.getString(
                    if (sending) R.string.notif_title_send else R.string.notif_title_receive,
                ),
            )
            .setContentText(text)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setContentIntent(open)
            .addAction(
                android.R.drawable.ic_menu_close_clear_cancel,
                strings.getString(R.string.action_stop),
                cancel,
            )
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .build()
    }

    private fun progressText(done: Long, total: Long): String =
        if (total > 0) {
            // Localised so Persian can word it ("… از …"), which also keeps the
            // bidi algorithm from reordering two LTR numbers around a bare slash.
            strings().getString(
                R.string.notif_progress,
                humanBytes(done),
                humanBytes(total),
            )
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
        // Locale.ROOT: a size is a number followed by a unit symbol, and Persian
        // digits or a Persian decimal separator inside "MiB" reads worse than
        // plain ASCII in every language.
        return String.format(Locale.ROOT, "%.1f %s", v, units[i])
    }

    override fun onDestroy() {
        // Belt and braces: the coroutine's `finally` releases these too, but a
        // service can be destroyed without the coroutine getting that far.
        releaseWakeLock()
        wifiSession?.release()
        wifiSession = null
        scope.cancel()
        super.onDestroy()
    }

    companion object {
        private const val TAG = "TransferService"

        /** Wake lock tag, used to attribute the lock in `dumpsys power`. */
        private const val WAKE_LOCK_TAG = "mwri-drop:transfer"

        /** Upper bound on how long one transfer may hold the CPU awake. */
        private const val WAKE_LOCK_TIMEOUT_MS = 2L * 60L * 60L * 1000L

        const val NOTIFICATION_ID = 1001

        /** Distinct from [NOTIFICATION_ID] so stopping the foreground cannot eat it. */
        private const val TERMINAL_NOTIFICATION_ID = 1002

        const val DEFAULT_PORT = 47820

        const val ACTION_START_SEND = "dev.mwri.mwridrop.START_SEND"
        const val ACTION_START_RECEIVE = "dev.mwri.mwridrop.START_RECEIVE"
        const val ACTION_CANCEL = "dev.mwri.mwridrop.CANCEL"

        /**
         * State broadcast: this app only. Sent by the service with
         * `setPackage(packageName)` and received with
         * `ContextCompat.registerReceiver(..., RECEIVER_NOT_EXPORTED)`, so no
         * other app can drive the UI and nothing here leaves the process's own
         * package.
         */
        const val ACTION_STATE = "dev.mwri.mwridrop.TRANSFER_STATE"
        const val EXTRA_STATE = "state"

        const val STATE_RUNNING = "running"
        const val STATE_DONE = "done"
        const val STATE_FAILED = "failed"
        const val STATE_CANCELLED = "cancelled"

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

        /**
         * Stop the transfer in progress, the same thing the notification's
         * action does.
         *
         * Called from the UI while a transfer runs, so the process is in the
         * foreground and `startService` is allowed; if nothing is running, the
         * service starts, sees [ACTION_CANCEL], and stops itself.
         */
        fun stop(context: Context) {
            val intent = Intent(context, TransferService::class.java)
                .setAction(ACTION_CANCEL)
            runCatching { context.startService(intent) }
                .onFailure { Log.w(TAG, "could not ask the transfer to stop: ${it.message}") }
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
