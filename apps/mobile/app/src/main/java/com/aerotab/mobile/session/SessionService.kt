package com.aerotab.mobile.session

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import com.aerotab.mobile.AeroTabApplication
import com.aerotab.mobile.MainActivity
import com.aerotab.mobile.R

/**
 * Foreground keep-alive service preventing Android Doze/background throttling from killing
 * open SSH sockets, SFTP transfers, and port-forwarding tunnels.
 */
class SessionService : Service() {
    override fun onCreate() {
        super.onCreate()
        ensureChannel()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_DISCONNECT_ALL) {
            val app = application as? AeroTabApplication
            app?.graph?.sessions?.closeAll()
            stopSelf()
            return START_NOT_STICKY
        }

        val shells = intent?.getIntExtra(EXTRA_COUNT, 0) ?: 0
        val tunnels = intent?.getIntExtra(EXTRA_TUNNELS, 0) ?: 0
        val notif = buildNotification(shells, tunnels)
        val fgsType = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            ServiceInfo.FOREGROUND_SERVICE_TYPE_REMOTE_MESSAGING
        } else {
            0
        }
        ServiceCompat.startForeground(
            this,
            NOTIFICATION_ID,
            notif,
            fgsType,
        )
        return START_STICKY
    }

    override fun onBind(intent: Intent?): IBinder? = null

    private fun buildNotification(shells: Int, tunnels: Int): Notification {
        val openIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val openPi = PendingIntent.getActivity(
            this,
            0,
            openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val stopIntent = Intent(this, SessionService::class.java).apply {
            action = ACTION_DISCONNECT_ALL
        }
        val stopPi = PendingIntent.getService(
            this,
            1,
            stopIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val summary = buildList {
            if (shells > 0) add("$shells SSH session(s)")
            if (tunnels > 0) add("$tunnels tunnel(s)")
        }.ifEmpty { listOf("Active background connection") }.joinToString(" • ")

        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_stat_terminal)
            .setContentTitle(getString(R.string.app_name))
            .setContentText(summary)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setContentIntent(openPi)
            .addAction(0, getString(R.string.action_disconnect_all), stopPi)
            .build()
    }

    private fun ensureChannel() {
        val nm = getSystemService(NotificationManager::class.java)
        if (nm.getNotificationChannel(CHANNEL_ID) == null) {
            val channel = NotificationChannel(
                CHANNEL_ID,
                getString(R.string.service_channel_name),
                NotificationManager.IMPORTANCE_LOW,
            ).apply {
                description = getString(R.string.service_channel_desc)
            }
            nm.createNotificationChannel(channel)
        }
    }

    companion object {
        const val CHANNEL_ID = "aerotab_sessions"
        const val NOTIFICATION_ID = 4001
        const val EXTRA_COUNT = "extra_shells"
        const val EXTRA_TUNNELS = "extra_tunnels"
        const val ACTION_DISCONNECT_ALL = "com.aerotab.mobile.ACTION_DISCONNECT_ALL"
    }
}
