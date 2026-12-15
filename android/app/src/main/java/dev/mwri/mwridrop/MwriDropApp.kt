package dev.mwri.mwridrop

import android.app.Application
import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Context
import android.os.Build
import dev.mwri.mwridrop.i18n.AppLanguage

class MwriDropApp : Application() {

    override fun onCreate() {
        super.onCreate()
        ensureTransferChannel(this)
    }

    companion object {
        const val CHANNEL_ID = "transfers"

        /**
         * Create the one low-importance channel for the transfer notification.
         *
         * Deliberately low: a file transfer is a background operation the user
         * started, not something that should buzz. Progress lives in the
         * notification body, updated in place.
         *
         * The channel's name and description are shown in Settings → Apps →
         * mwri-drop → Notifications, so they are user-visible strings and are
         * translated like any other. They are read through [AppLanguage], not
         * `getString`, because this runs at process start — which may have
         * happened before the user's language was applied to the process.
         *
         * Called again from [dev.mwri.mwridrop.transfer.TransferService] when it
         * goes foreground: creating a channel that already exists updates its
         * name and description (the rest of a channel is immutable), so a
         * language switch is reflected without reinstalling the app.
         */
        fun ensureTransferChannel(context: Context) {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
            val manager = context.getSystemService(NotificationManager::class.java) ?: return
            val channel = NotificationChannel(
                CHANNEL_ID,
                AppLanguage.string(context, R.string.notif_channel_name),
                NotificationManager.IMPORTANCE_LOW,
            ).apply {
                description = AppLanguage.string(context, R.string.notif_channel_desc)
                setShowBadge(false)
            }
            manager.createNotificationChannel(channel)
        }
    }
}
