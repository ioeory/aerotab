package com.aerotab.mobile.session

import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Context
import androidx.core.app.NotificationCompat
import com.aerotab.mobile.R

class TransferNotifier(private val context: Context) {
    private val nm = context.getSystemService(NotificationManager::class.java)

    init {
        if (nm.getNotificationChannel(CHANNEL_ID) == null) {
            nm.createNotificationChannel(
                NotificationChannel(
                    CHANNEL_ID,
                    context.getString(R.string.transfer_channel_name),
                    NotificationManager.IMPORTANCE_LOW,
                ),
            )
        }
    }

    fun updateProgress(id: Int, title: String, transferred: Long, total: Long) {
        val builder = NotificationCompat.Builder(context, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_stat_terminal)
            .setContentTitle(title)
            .setOnlyAlertOnce(true)
            .setOngoing(true)
        if (total > 0) {
            val pct = ((transferred * 100L) / total).toInt().coerceIn(0, 100)
            builder.setProgress(100, pct, false)
            builder.setContentText("$pct% (${transferred / 1024} KiB / ${total / 1024} KiB)")
        } else {
            builder.setProgress(0, 0, true)
            builder.setContentText("${transferred / 1024} KiB")
        }
        nm.notify(id, builder.build())
    }

    fun finish(id: Int, title: String, detail: String) {
        val notif = NotificationCompat.Builder(context, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_stat_terminal)
            .setContentTitle(title)
            .setContentText(detail)
            .setAutoCancel(true)
            .build()
        nm.notify(id, notif)
    }

    companion object {
        private const val CHANNEL_ID = "aerotab_sftp_transfers"
    }
}
