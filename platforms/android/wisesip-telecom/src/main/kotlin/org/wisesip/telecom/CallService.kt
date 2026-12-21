package org.wisesip.telecom

import android.app.Notification
import android.app.NotificationManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat
import java.util.concurrent.ConcurrentHashMap

private const val TAG = "WiseSipCallService"
private const val EXTRA_ID = "org.wisesip.telecom.notification"

/**
 * The foreground service (type `phoneCall`) that keeps the process alive from the first incoming or outgoing call until
 * no call is left; its notification is the call notification. [IncomingCallNotifier] drives it: it never needs to be
 * started by the app.
 */
class CallService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val id = intent?.getIntExtra(EXTRA_ID, 0) ?: 0
        // A start must always be followed by startForeground, or the system stops the app: a call that has gone in the
        // meantime gets a bare notification that goes away with the service.
        val notification = pending[id] ?: NotificationCompat.Builder(this, channel)
            .setSmallIcon(icon).setCategory(NotificationCompat.CATEGORY_CALL).build()
        if (Build.VERSION.SDK_INT >= 29) {
            startForeground(id, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_PHONE_CALL)
        } else {
            startForeground(id, notification)
        }
        foregroundId = id
        running = true
        if (pending[id] == null) hide(this, id)
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        running = false
        foregroundId = 0
        super.onDestroy()
    }

    internal companion object {
        private val pending = ConcurrentHashMap<Int, Notification>()

        @Volatile
        private var running = false

        @Volatile
        private var foregroundId = 0

        @Volatile
        private var channel = ""

        @Volatile
        private var icon = android.R.drawable.sym_call_incoming

        /** Shows [notification] as the notification of the call [id]; the first one starts the service. */
        fun show(context: Context, id: Int, notification: Notification, channelId: String, smallIcon: Int) {
            channel = channelId
            icon = smallIcon
            pending[id] = notification
            val manager = context.getSystemService(NotificationManager::class.java)
            if (running) {
                manager.notify(id, notification)
                return
            }
            try {
                ContextCompat.startForegroundService(context, serviceIntent(context, id))
            } catch (e: Exception) {
                // The system may refuse a foreground service started from the background: the notification still shows.
                Log.w(TAG, "the call service did not start", e)
                manager.notify(id, notification)
            }
        }

        /** Removes the notification of the call [id]; the service stops with the last one. */
        fun hide(context: Context, id: Int) {
            pending.remove(id)
            val manager = context.getSystemService(NotificationManager::class.java)
            manager.cancel(id)
            if (pending.isEmpty()) {
                context.stopService(Intent(context, CallService::class.java))
            } else if (running && id == foregroundId) {
                // The notification that kept the service in the foreground is gone: another call takes its place.
                val next = pending.entries.first()
                try {
                    ContextCompat.startForegroundService(context, serviceIntent(context, next.key))
                } catch (e: Exception) {
                    Log.w(TAG, "the call service did not move to another call", e)
                }
            }
        }

        private fun serviceIntent(context: Context, id: Int) =
            Intent(context, CallService::class.java).putExtra(EXTRA_ID, id)
    }
}
