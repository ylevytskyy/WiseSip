package org.wisesip.telecom

import android.content.Context
import android.net.Uri
import android.telecom.DisconnectCause
import androidx.core.telecom.CallAttributesCompat
import androidx.core.telecom.CallControlResult
import androidx.core.telecom.CallControlScope
import androidx.core.telecom.CallEndpointCompat
import androidx.core.telecom.CallsManager
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch

/** One call as Telecom is told of it. [address] is the remote's user part. */
internal data class SystemCallInfo(
    val address: String,
    val displayName: String,
    val incoming: Boolean,
    val video: Boolean,
)

/** Why a call is disconnected as Telecom hears it. */
internal enum class SystemDisconnect { Remote, Missed, Local, Busy, Error }

/** Where Telecom plays the call's audio. */
internal enum class AudioRoute { Earpiece, Speaker, Bluetooth, WiredHeadset, Unknown }

/**
 * What Telecom asks of the app for one call (an answer, hold or disconnect from the system screen, a watch or a
 * headset). Returning normally confirms the request; throwing refuses it.
 */
internal interface SystemCallRequests {
    suspend fun answer(video: Boolean)
    suspend fun disconnect()
    suspend fun setActive()
    suspend fun setInactive()
}

/** What the app tells Telecom about one call it has added. A refused report throws. */
internal interface SystemCallControl {
    suspend fun answer(video: Boolean)
    suspend fun setActive()
    suspend fun setInactive()
    suspend fun disconnect(cause: SystemDisconnect)

    /** The audio route Telecom chose, each time it changes. */
    val route: Flow<AudioRoute>
}

/** The calls of `CallsManager` that the controller uses, so a JVM test can pass a fake. */
internal interface SystemCalls {
    /** Registers the app with Telecom; throws when the system refuses. */
    fun register(supportsVideo: Boolean)

    /**
     * Adds a call to Telecom and runs [session] while it lasts; returns when Telecom has dropped the call.
     * Throws when Telecom refuses to add it.
     */
    suspend fun addCall(
        info: SystemCallInfo,
        requests: SystemCallRequests,
        session: suspend CoroutineScope.(SystemCallControl) -> Unit,
    )
}

/** The real [SystemCalls], on `androidx.core:core-telecom`. */
internal class CoreTelecomSystemCalls(context: Context) : SystemCalls {
    private val manager = CallsManager(context.applicationContext)

    override fun register(supportsVideo: Boolean) {
        val video = if (supportsVideo) CallsManager.CAPABILITY_SUPPORTS_VIDEO_CALLING else 0
        manager.registerAppWithTelecom(CallsManager.CAPABILITY_BASELINE or video)
    }

    override suspend fun addCall(
        info: SystemCallInfo,
        requests: SystemCallRequests,
        session: suspend CoroutineScope.(SystemCallControl) -> Unit,
    ) {
        val attributes = CallAttributesCompat(
            displayName = info.displayName,
            address = Uri.fromParts("sip", info.address, null),
            direction = if (info.incoming) CallAttributesCompat.DIRECTION_INCOMING else CallAttributesCompat.DIRECTION_OUTGOING,
            callType = if (info.video) CallAttributesCompat.CALL_TYPE_VIDEO_CALL else CallAttributesCompat.CALL_TYPE_AUDIO_CALL,
            callCapabilities = CallAttributesCompat.SUPPORTS_SET_INACTIVE,
        )
        manager.addCall(
            attributes,
            { type -> requests.answer(type == CallAttributesCompat.CALL_TYPE_VIDEO_CALL) },
            { _ -> requests.disconnect() },
            { requests.setActive() },
            { requests.setInactive() },
        ) {
            val control = CoreTelecomControl(this)
            launch { session(control) }
        }
    }
}

private class CoreTelecomControl(private val scope: CallControlScope) : SystemCallControl {
    override suspend fun answer(video: Boolean) {
        val type = if (video) CallAttributesCompat.CALL_TYPE_VIDEO_CALL else CallAttributesCompat.CALL_TYPE_AUDIO_CALL
        scope.answer(type).orThrow("answer")
    }

    override suspend fun setActive() = scope.setActive().orThrow("setActive")
    override suspend fun setInactive() = scope.setInactive().orThrow("setInactive")

    override suspend fun disconnect(cause: SystemDisconnect) {
        val code = when (cause) {
            SystemDisconnect.Remote -> DisconnectCause.REMOTE
            SystemDisconnect.Missed -> DisconnectCause.MISSED
            SystemDisconnect.Local -> DisconnectCause.LOCAL
            SystemDisconnect.Busy -> DisconnectCause.BUSY
            SystemDisconnect.Error -> DisconnectCause.ERROR
        }
        scope.disconnect(DisconnectCause(code)).orThrow("disconnect")
    }

    override val route: Flow<AudioRoute> = scope.currentCallEndpoint.map {
        when (it.type) {
            CallEndpointCompat.TYPE_EARPIECE -> AudioRoute.Earpiece
            CallEndpointCompat.TYPE_SPEAKER -> AudioRoute.Speaker
            CallEndpointCompat.TYPE_BLUETOOTH -> AudioRoute.Bluetooth
            CallEndpointCompat.TYPE_WIRED_HEADSET -> AudioRoute.WiredHeadset
            else -> AudioRoute.Unknown
        }
    }

    private fun CallControlResult.orThrow(what: String) {
        if (this is CallControlResult.Error) throw IllegalStateException("Telecom refused $what (error code $errorCode)")
    }
}
