package org.wisesip.telecom

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import androidx.core.app.NotificationCompat
import androidx.core.app.Person
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.transformWhile
import kotlinx.coroutines.launch
import org.wisesip.Call
import org.wisesip.CallState
import org.wisesip.Phone
import org.wisesip.PhoneException

internal enum class CallAction { Answer, Decline, HangUp }

/** One call notification as the app means it, before Android's classes are involved. */
internal data class CallNotification(
    val callId: Long,
    val caller: String,
    val kind: Kind,
    val video: Boolean,
    val actions: List<CallAction>,
    val fullScreenIntent: Boolean,
) {
    enum class Kind { Incoming, Ongoing }
}

/** Posts and removes call notifications, so a JVM test can pass a fake. */
internal interface Notifier {
    fun post(notification: CallNotification)
    fun cancel(callId: Long)
}

/**
 * Shows each call of [phone] as a call notification and rings while one rings here: an incoming call gets the
 * incoming-call notification (Answer, Decline, a full-screen intent) and the ringer; once it is active the notification
 * becomes the ongoing one (Hang up); once it has ended the notification is removed. An outgoing call gets the ongoing
 * notification at once. What the ringer is asked for follows [ringerMode] at the moment a call starts to ring.
 */
internal class IncomingCallNotifier(
    private val phone: Phone,
    private val notifier: Notifier,
    private val ringer: Ringer,
    private val ringerMode: () -> RingerMode,
    private val vibrate: Boolean,
    private val scope: CoroutineScope,
) : AutoCloseable {
    private val tracked = HashSet<Long>()
    private val ringing = HashSet<Long>()
    private val shownIds = HashSet<Long>()
    private val sessions = CopyOnWriteArrayList<Job>()
    private val calls = CopyOnWriteArrayList<Call>()
    private val collector: Job = scope.launch {
        phone.calls.collect { current ->
            for (call in current) {
                if (tracked.add(call.id)) {
                    calls += call
                    sessions += scope.launch { track(call) }
                }
            }
        }
    }

    /** What the user chose on a notification: Answer, Decline or Hang up. A refusal of the core is left to the screen. */
    fun onAction(callId: Long, action: CallAction) {
        val call = calls.firstOrNull { it.id == callId } ?: return
        try {
            when (action) {
                CallAction.Answer -> call.answer(video = call.hasVideo.value)
                CallAction.Decline -> call.decline()
                CallAction.HangUp -> call.hangUp()
            }
        } catch (_: PhoneException) {
            // The call is over or the phone stopped: the state flow says so next.
        }
    }

    /** Suspends until every call seen so far has ended. */
    suspend fun join() {
        for (session in sessions.toList()) session.join()
    }

    override fun close() {
        collector.cancel()
        for (session in sessions) session.cancel()
        synchronized(ringing) {
            if (ringing.isNotEmpty()) ringer.stop()
            ringing.clear()
        }
        for (id in synchronized(shownIds) { shownIds.toList().also { shownIds.clear() } }) notifier.cancel(id)
    }

    private suspend fun track(call: Call) {
        val caller = userPart(call.remote)
        var shown: CallNotification.Kind? = null
        call.state.transformWhile { emit(it); it !is CallState.Ended }.collect { state ->
            when (state) {
                is CallState.Ended -> {
                    stopRinging(call.id)
                    if (shown != null && synchronized(shownIds) { shownIds.remove(call.id) }) notifier.cancel(call.id)
                }
                CallState.Incoming -> if (shown == null) {
                    shown = CallNotification.Kind.Incoming
                    startRinging(call.id)
                    synchronized(shownIds) { shownIds += call.id }
                    notifier.post(
                        CallNotification(
                            call.id, caller, CallNotification.Kind.Incoming, call.hasVideo.value,
                            listOf(CallAction.Answer, CallAction.Decline), fullScreenIntent = true,
                        ),
                    )
                }
                else -> if (shown != CallNotification.Kind.Ongoing) {
                    shown = CallNotification.Kind.Ongoing
                    stopRinging(call.id)
                    synchronized(shownIds) { shownIds += call.id }
                    notifier.post(
                        CallNotification(
                            call.id, caller, CallNotification.Kind.Ongoing, call.hasVideo.value,
                            listOf(CallAction.HangUp), fullScreenIntent = false,
                        ),
                    )
                }
            }
        }
    }

    private fun startRinging(callId: Long) = synchronized(ringing) {
        val first = ringing.isEmpty()
        ringing += callId
        if (!first) return@synchronized
        val (sound, shake) = when (ringerMode()) {
            RingerMode.Silent -> false to false
            RingerMode.Vibrate -> false to vibrate
            RingerMode.Normal -> true to vibrate
        }
        if (sound || shake) ringer.start(sound, shake)
    }

    private fun stopRinging(callId: Long) = synchronized(ringing) {
        if (ringing.remove(callId) && ringing.isEmpty()) ringer.stop()
    }
}

internal const val CHANNEL_ID = "wisesip_calls"
private const val ACTION_CALL = "org.wisesip.telecom.CALL_ACTION"
private const val EXTRA_CALL = "org.wisesip.telecom.call"
private const val EXTRA_ACTION = "org.wisesip.telecom.action"

/** The notification id of a call. */
internal fun notificationId(callId: Long): Int = NOTIFICATION_BASE + (callId and 0xFFFFFL).toInt()

private const val NOTIFICATION_BASE = 0x57530000

/** The intent that opens [IncomingCallActivity] for a call. */
internal fun incomingCallIntent(context: Context, callId: Long): Intent =
    Intent(context, IncomingCallActivity::class.java)
        .putExtra(EXTRA_CALL, callId)
        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_NO_USER_ACTION)

internal fun callIdOf(intent: Intent): Long = intent.getLongExtra(EXTRA_CALL, -1L)

/** The real [Notifier]: `NotificationCompat.CallStyle` notifications on a high-importance channel, kept up by [CallService]. */
internal class SystemNotifier(private val context: Context, private val config: IncomingCallUiConfig) : Notifier {
    private val app = context.applicationContext

    init {
        val channel = NotificationChannel(CHANNEL_ID, config.channelName, NotificationManager.IMPORTANCE_HIGH).apply {
            // The app rings by itself (Ringer): Telecom plays no ringtone for the calls of a self-managed app.
            setSound(null, null)
            enableVibration(false)
        }
        app.getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
    }

    override fun post(notification: CallNotification) {
        val person = Person.Builder().setName(notification.caller.ifEmpty { config.channelName }).setImportant(true).build()
        val screen = PendingIntent.getActivity(
            app, notificationId(notification.callId), incomingCallIntent(app, notification.callId),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val style = when (notification.kind) {
            CallNotification.Kind.Incoming -> NotificationCompat.CallStyle
                .forIncomingCall(person, action(notification.callId, CallAction.Decline), action(notification.callId, CallAction.Answer))
                .setIsVideo(notification.video)
            CallNotification.Kind.Ongoing -> NotificationCompat.CallStyle
                .forOngoingCall(person, action(notification.callId, CallAction.HangUp))
                .setIsVideo(notification.video)
        }
        val builder = NotificationCompat.Builder(app, CHANNEL_ID)
            .setSmallIcon(config.smallIcon)
            .setStyle(style)
            .setCategory(NotificationCompat.CATEGORY_CALL)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setContentIntent(screen)
        if (notification.fullScreenIntent) builder.setFullScreenIntent(screen, true)
        CallService.show(app, notificationId(notification.callId), builder.build(), CHANNEL_ID, config.smallIcon)
    }

    override fun cancel(callId: Long) = CallService.hide(app, notificationId(callId))

    private fun action(callId: Long, action: CallAction): PendingIntent {
        val intent = Intent(app, CallActionReceiver::class.java)
            .setAction(ACTION_CALL + "." + action.name)
            .putExtra(EXTRA_CALL, callId)
            .putExtra(EXTRA_ACTION, action.name)
        return PendingIntent.getBroadcast(
            app, notificationId(callId) * 3 + action.ordinal, intent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
    }
}

/** Delivers a tap on Answer, Decline or Hang up of a call notification to the running phone's UI. */
class CallActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val action = intent.getStringExtra(EXTRA_ACTION)?.let { name -> CallAction.entries.firstOrNull { it.name == name } } ?: return
        IncomingCallUiRegistry.current?.notifier?.onAction(callIdOf(intent), action)
    }
}
