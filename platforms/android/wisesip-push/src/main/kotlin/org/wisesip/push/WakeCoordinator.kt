package org.wisesip.push

import android.app.Notification
import android.app.NotificationChannel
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
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import org.wisesip.Phone
import org.wisesip.telecom.IncomingCallUiConfig

/** What the gateway's push says (the data fields of the FCM message; `push-sender/src/fcm.rs`). */
internal data class WakePush(val callId: String, val caller: String, val callerName: String, val video: Boolean) {
    companion object {
        /** The push of the gateway, or null for a message that is not one (all four fields are the gateway's mark). */
        fun parse(data: Map<String, String>): WakePush? {
            val callId = data["call_id"]?.takeIf { it.isNotEmpty() } ?: return null
            val caller = data["caller"] ?: return null
            val callerName = data["caller_name"] ?: return null
            val video = data["video"] ?: return null
            return WakePush(callId, caller, callerName, video == "true")
        }
    }
}

/** The part of the sign-in the wake needs: a phone that is up from the stored account, and a note when the wake is over. */
internal interface WakeHost {
    /** The phone, started from the stored sign-in when there is none; null when nobody is signed in. Counts one wake. */
    suspend fun phoneForWake(): Phone?

    /** One wake is over (the call arrived, or did not): the phone may go back to sleep. */
    fun wakeEnded()
}

/** The foreground service that keeps the process alive while a call is on its way; a test passes a fake. */
internal interface ConnectingService {
    /** Starts the service in the foreground with a "connecting call" notification. */
    fun start(callId: String, caller: String)

    /** Removes that notification; the service stops when no call notification is left. */
    fun stop()
}

/**
 * What the app does when a push says a call is on its way: (1) the call service starts in the foreground at once,
 * (2) the phone is set up from the stored sign-in and registers, (3) the incoming call with the push's SIP Call-ID is
 * waited for, and the incoming-call UI of `:wisesip-telecom` (which watches the phone's calls) shows it. When no such call
 * arrives within [timeoutMs] the service stops. A push for a call already handled changes nothing.
 */
internal class WakeCoordinator(
    private val host: WakeHost,
    private val service: ConnectingService,
    private val scope: CoroutineScope,
    private val timeoutMs: Long = CALL_WAIT_MS,
    private val handoverMs: Long = HANDOVER_MS,
) {
    private val handled = LinkedHashSet<String>()

    /** True when the push is new and is being handled; false when its call was handled already. */
    fun onPush(push: WakePush): Boolean {
        synchronized(handled) {
            if (!handled.add(push.callId)) return false
            if (handled.size > REMEMBERED) handled.remove(handled.first())
        }
        // Before anything else: the process must stay alive while the phone registers.
        service.start(push.callId, push.caller)
        scope.launch { follow(push) }
        return true
    }

    /** Sets the phone up and waits for the INVITE; the service and the wake end however this ends. */
    private suspend fun follow(push: WakePush) {
        try {
            val call = withTimeoutOrNull(timeoutMs) {
                val phone = host.phoneForWake() ?: return@withTimeoutOrNull null
                phone.calls.first { calls -> calls.any { it.sipCallId == push.callId } }
            }
            // The incoming-call UI watches the same phone: it posts its own notification, then ours goes.
            if (call != null) delay(handoverMs)
        } finally {
            service.stop()
            host.wakeEnded()
        }
    }

    companion object {
        /** How long the app waits for the INVITE after the push (the gateway forwards it as soon as the phone registers). */
        const val CALL_WAIT_MS = 10_000L

        /** How long the "connecting call" notification stays after the call arrived, so that the incoming-call UI has posted its own. */
        const val HANDOVER_MS = 1_000L
        const val REMEMBERED = 64
    }
}

/**
 * The real [ConnectingService]: a foreground service of its own (type `phoneCall`, like `:wisesip-telecom`'s `CallService`)
 * with a "connecting call" notification. It is not `CallService`: that one belongs to the incoming-call UI, whose
 * notifications must be the ones the service holds in the foreground (the system refuses a call-style update of any other).
 * When the call arrives, the UI starts `CallService` by itself, and this one stops.
 */
internal class SystemConnectingService(context: Context, private val config: IncomingCallUiConfig) : ConnectingService {
    private val app = context.applicationContext
    private val started = AtomicBoolean(false)

    override fun start(callId: String, caller: String) {
        val manager = app.getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(NotificationChannel(CHANNEL_ID, "Connecting call", NotificationManager.IMPORTANCE_LOW))
        val notification = NotificationCompat.Builder(app, CHANNEL_ID)
            .setSmallIcon(config.smallIcon)
            .setContentTitle(caller.ifEmpty { config.channelName })
            .setContentText("Connecting call")
            .setCategory(NotificationCompat.CATEGORY_CALL)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .build()
        started.set(true)
        try {
            ContextCompat.startForegroundService(app, Intent(app, WakeService::class.java).putExtra(EXTRA_NOTIFICATION, notification))
        } catch (e: Exception) {
            // The system may refuse a foreground service started from the background: the call may still ring without it.
            Log.w(TAG, "the connecting service did not start", e)
            started.set(false)
        }
    }

    override fun stop() {
        if (started.compareAndSet(true, false)) app.stopService(Intent(app, WakeService::class.java))
    }

    internal companion object {
        const val CHANNEL_ID = "wisesip_connecting"
        const val EXTRA_NOTIFICATION = "org.wisesip.push.notification"
        const val NOTIFICATION_ID = 0x57505001
    }
}

/** Holds the process in the foreground while a call is on its way (see [SystemConnectingService]); it has no work of its own. */
class WakeService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        // A start must always be followed by startForeground, or the system stops the app.
        val notification = notificationOf(intent) ?: NotificationCompat.Builder(this, SystemConnectingService.CHANNEL_ID)
            .setSmallIcon(android.R.drawable.sym_call_incoming).setCategory(NotificationCompat.CATEGORY_CALL).build()
        if (Build.VERSION.SDK_INT >= 29) {
            startForeground(SystemConnectingService.NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_PHONE_CALL)
        } else {
            startForeground(SystemConnectingService.NOTIFICATION_ID, notification)
        }
        return START_NOT_STICKY
    }

    @Suppress("DEPRECATION")
    private fun notificationOf(intent: Intent?): Notification? = intent?.getParcelableExtra(SystemConnectingService.EXTRA_NOTIFICATION)
}

private const val TAG = "WiseSipPush"
