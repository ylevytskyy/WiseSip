package org.wisesip.telecom

import android.app.NotificationManager
import android.content.Context
import android.os.Build
import androidx.core.app.NotificationManagerCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import org.wisesip.Phone
import org.wisesip.Registration

/** The incoming-call UI that is on, for [IncomingCallActivity] and [CallActionReceiver] to reach. */
internal object IncomingCallUiRegistry {
    class Active(val phone: Phone, val notifier: IncomingCallNotifier, val config: IncomingCallUiConfig)

    @Volatile
    var current: Active? = null
}

private const val STOP_GRACE_MS = 2_000L

/**
 * Shows a call that rings here the way Android wants it: a call notification with Answer and Decline, a full-screen
 * screen over the lock screen ([IncomingCallActivity]), the ringtone and the vibration (the ringer switch is respected),
 * and a foreground service ([CallService]) for as long as a call lasts. Returns the handle that ends it (it also ends by
 * itself when the phone is stopped). One phone at a time has this UI: a second call replaces the first.
 *
 * Keeping the phone registered while the app is in the background is the app's job; a call for a process that is not
 * running needs push. What keeps the screen from showing is told by [incomingCallUiProblems].
 */
fun Phone.enableIncomingCallUi(context: Context, config: IncomingCallUiConfig = IncomingCallUiConfig()): AutoCloseable {
    val app = context.applicationContext
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    val notifier = IncomingCallNotifier(
        phone = this,
        notifier = SystemNotifier(app, config),
        ringer = SystemRinger(app, config.ringtone),
        ringerMode = { ringerModeOf(app) },
        vibrate = config.vibrate,
        scope = scope,
    )
    val active = IncomingCallUiRegistry.Active(this, notifier, config)
    IncomingCallUiRegistry.current = active
    fun off() {
        notifier.close()
        scope.cancel()
        if (IncomingCallUiRegistry.current === active) IncomingCallUiRegistry.current = null
    }
    scope.launch {
        registration.first { it is Registration.Stopped }
        // The calls end with the phone: their notifications are removed before the UI goes.
        withTimeoutOrNull(STOP_GRACE_MS) { notifier.join() }
        off()
    }
    return AutoCloseable { off() }
}

/**
 * What keeps the incoming-call screen from showing for this app now: [IncomingCallUiProblem.NotificationsNotAllowed]
 * (the user switched them off, or has not granted `POST_NOTIFICATIONS`) and [IncomingCallUiProblem.FullScreenIntentNotAllowed]
 * (Android 14 and up: the user may take the permission away). An empty list means nothing is in the way. With the second
 * problem a call still shows as a heads-up notification with its two actions.
 */
@Suppress("UnusedReceiverParameter")
fun Phone.incomingCallUiProblems(context: Context): List<IncomingCallUiProblem> {
    val app = context.applicationContext
    val manager = app.getSystemService(NotificationManager::class.java)
    return incomingCallUiProblemsOf(
        notificationsAllowed = NotificationManagerCompat.from(app).areNotificationsEnabled() &&
            manager.getNotificationChannel(CHANNEL_ID)?.importance != NotificationManager.IMPORTANCE_NONE,
        fullScreenIntentAllowed = Build.VERSION.SDK_INT < 34 || manager.canUseFullScreenIntent(),
    )
}

/** The rule of [incomingCallUiProblems], apart from the device. */
internal fun incomingCallUiProblemsOf(notificationsAllowed: Boolean, fullScreenIntentAllowed: Boolean): List<IncomingCallUiProblem> = listOfNotNull(
    IncomingCallUiProblem.NotificationsNotAllowed.takeUnless { notificationsAllowed },
    IncomingCallUiProblem.FullScreenIntentNotAllowed.takeUnless { fullScreenIntentAllowed },
)
