package dev.mwri.mwridrop

import android.app.Application
import android.app.NotificationChannel
import android.app.NotificationManager
import android.os.Build

class MwriDropApp : Application() {

    override fun onCreate() {
        super.onCreate()
        createNotificationChannel()
    }

    /**
     * One low-importance channel for the transfer notification.
     *
     * Deliberately low: a file transfer is a background operation the user
     * started, not something that should buzz. Progress lives in the
     * notification body, updated in place.
     */
    private fun createNotificationChannel() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        val manager = getSystemService(NotificationManager::class.java) ?: return
        val channel = NotificationChannel(
            CHANNEL_ID,
            getString(R.string.notif_channel_name),
            NotificationManager.IMPORTANCE_LOW,
        ).apply {
            description = getString(R.string.notif_channel_desc)
            setShowBadge(false)
        }
        manager.createNotificationChannel(channel)
    }

    companion object {
        const val CHANNEL_ID = "transfers"
    }
}
