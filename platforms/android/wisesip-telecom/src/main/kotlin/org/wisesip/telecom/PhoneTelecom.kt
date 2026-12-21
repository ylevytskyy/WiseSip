package org.wisesip.telecom

import android.content.Context
import android.util.Log
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import org.wisesip.Phone
import org.wisesip.Registration
import org.wisesip.media.AudioOutput

private const val TAG = "WiseSipTelecom"

/** The output of the SDK's audio driver that matches the route Telecom chose. */
internal fun AudioRoute.toOutput(): AudioOutput = when (this) {
    AudioRoute.Earpiece -> AudioOutput.Earpiece
    AudioRoute.Speaker -> AudioOutput.Speaker
    AudioRoute.Bluetooth -> AudioOutput.Bluetooth
    AudioRoute.WiredHeadset -> AudioOutput.WiredHeadset
    AudioRoute.Unknown -> AudioOutput.Default
}

/** How long the reports of the last calls get once the phone has stopped. */
private const val STOP_GRACE_MS = 2_000L

/**
 * Adds every call of this phone to Telecom (through `androidx.core:core-telecom`): the system, a watch or a headset can
 * answer, end, hold and resume them, and Telecom hears how each call goes. Returns the handle that ends it (it also ends
 * by itself when the phone is stopped). Throws when the system refuses the registration of the app, for instance on a
 * device without the Telecom feature. The app needs the `MANAGE_OWN_CALLS` permission (this library's manifest declares
 * it) and, to keep calls alive in the background, a foreground service of type `phoneCall`.
 *
 * The audio route Telecom chooses is applied to the SDK's speaker (as its preferred output device).
 */
fun Phone.enableTelecom(context: Context, config: TelecomConfig = TelecomConfig()): AutoCloseable {
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    val controller = try {
        SystemCallController(
            phone = this,
            system = CoreTelecomSystemCalls(context),
            config = config,
            scope = scope,
            onRoute = { setAudioRoute(it.toOutput()) },
            log = { message, error -> Log.w(TAG, message, error) },
        )
    } catch (e: Exception) {
        scope.cancel()
        throw e
    }
    scope.launch {
        registration.first { it is Registration.Stopped }
        // The calls end with the phone: they are told to Telecom before the controller goes.
        withTimeoutOrNull(STOP_GRACE_MS) { controller.join() }
        scope.cancel()
    }
    return AutoCloseable {
        controller.close()
        scope.cancel()
    }
}
