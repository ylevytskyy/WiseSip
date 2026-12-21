package org.wisesip.media

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder

/**
 * How many [org.wisesip.Accounts] of the process want the one [CallService], and whether it has begun, under one lock.
 * A service started with startForegroundService must call startForeground, or Android ends the app: so a stop that
 * comes before it has begun is left to the service, which ends as it begins.
 */
internal class CallServiceWish {
    private var holders = 0
    private var running = false

    @Synchronized
    fun want() {
        holders++
    }

    /**
     * One that wanted it no longer does (its calls ended, or its start was refused); true when nobody wants it any more
     * and it is running: the caller stops it, once.
     */
    @Synchronized
    fun unwant(): Boolean {
        if (holders > 0) holders--
        if (holders > 0 || !running) return false
        running = false
        return true
    }

    /** The service is in the foreground; false when nobody wants it any more and it stops itself. */
    @Synchronized
    fun begun(): Boolean {
        running = holders > 0
        return running
    }

    @Synchronized
    fun ended() {
        running = false
    }
}

/**
 * Keeps the process in the foreground while a call of an [org.wisesip.Accounts] is active: a foreground service of
 * type `phoneCall` with a quiet notification. Without it a locked phone runs the process in the background, where its
 * threads wake up late and the calls send silence.
 */
internal class CallKeepAlive(context: Context) : CallKeeper {
    private val app = context.applicationContext

    override fun start(): Boolean {
        wish.want()
        return try {
            app.startForegroundService(Intent(app, CallService::class.java))
            true
        } catch (e: Exception) {
            // Android 12 and later refuse it to an app in the background (ForegroundServiceStartNotAllowedException).
            if (wish.unwant()) app.stopService(Intent(app, CallService::class.java))
            deviceFailed("the call service could not start; the call goes on without it", e)
            false
        }
    }

    override fun stop() {
        if (wish.unwant()) app.stopService(Intent(app, CallService::class.java))
    }

    internal companion object {
        val wish = CallServiceWish()
    }
}

/** The foreground service of [CallKeepAlive]; public only so that Android can make it. */
class CallService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        try {
            val notification = notification()
            if (Build.VERSION.SDK_INT >= 29) {
                startForeground(NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_PHONE_CALL)
            } else {
                startForeground(NOTIFICATION_ID, notification)
            }
        } catch (e: Exception) {
            // The system may still refuse it here; the calls go on without it.
            deviceFailed("the call service could not go to the foreground; the call goes on without it", e)
            stopSelf(startId)
            return START_NOT_STICKY
        }
        if (!CallKeepAlive.wish.begun()) stopSelf(startId)
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        CallKeepAlive.wish.ended()
        super.onDestroy()
    }

    private fun notification(): Notification {
        val manager = getSystemService(NotificationManager::class.java)
        if (manager.getNotificationChannel(CHANNEL_ID) == null) {
            manager.createNotificationChannel(NotificationChannel(CHANNEL_ID, "Calls", NotificationManager.IMPORTANCE_LOW))
        }
        val open = packageManager.getLaunchIntentForPackage(packageName)?.let {
            PendingIntent.getActivity(this, 0, it, PendingIntent.FLAG_IMMUTABLE)
        }
        return Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.sym_call_outgoing)
            .setContentTitle("Call in progress")
            .setCategory(Notification.CATEGORY_CALL)
            .setOngoing(true)
            .setContentIntent(open)
            .build()
    }

    private companion object {
        const val CHANNEL_ID = "org.wisesip.calls"
        const val NOTIFICATION_ID = 0x5157
    }
}
