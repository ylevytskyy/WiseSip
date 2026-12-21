package org.wisesip.telecom

import android.app.Activity
import android.net.Uri

/**
 * How [enableIncomingCallUi] shows a call that rings here. [channelName] is the name the user sees for the notification
 * channel in the system settings; [smallIcon] is a drawable resource of the app for the status bar; [ringtone] is the
 * sound of a ringing call (null: the device's default ringtone); [vibrate] makes the phone vibrate while it rings;
 * [contentActivity] is the app's own call screen, opened after the call is answered (null: the call screen is the
 * app's business).
 */
data class IncomingCallUiConfig(
    val channelName: String = "Calls",
    val smallIcon: Int = android.R.drawable.sym_call_incoming,
    val ringtone: Uri? = null,
    val vibrate: Boolean = true,
    val contentActivity: Class<out Activity>? = null,
)

/** What keeps the incoming-call screen from showing; the app sends the user to the settings page that fixes it. */
enum class IncomingCallUiProblem {
    /** The user switched notifications off for the app (or has not granted `POST_NOTIFICATIONS` on Android 13 and up). */
    NotificationsNotAllowed,

    /** The app may not start a full-screen intent: a ringing call shows as a heads-up notification only. */
    FullScreenIntentNotAllowed,
}
