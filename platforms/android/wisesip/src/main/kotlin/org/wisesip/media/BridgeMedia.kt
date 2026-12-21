package org.wisesip.media

import android.Manifest
import kotlinx.coroutines.Deferred
import org.wisesip.MediaOptions

/**
 * The one device audio and the one camera of an [org.wisesip.Accounts]. The speaker, and the microphone when
 * asked, run while any call of any account is active, however many there are and whichever has the focus; the
 * microphone goes to the Bridge and the Bridge's audio comes to [play]. The camera runs while any active call has
 * video to send. `Automatic`: microphone, speaker and camera; `Synthetic`: the speaker only (the Core makes the
 * pictures); `Custom`: nothing (the app does it). Whatever the mode, the [keeper] runs while any call is active.
 * A missing microphone permission leaves the speaker, a missing
 * camera permission leaves out the pictures. Each device has a [DeviceSwitch] of its own, which says when a start that
 * failed is tried again; no call here waits for a device.
 */
internal class BridgeMedia(
    private val mode: MediaOptions,
    private val audio: AudioDriver?,
    val camera: CameraDriver? = null,
    /** Where the devices open and close. */
    run: (() -> Unit) -> Unit = { it() },
    private val keeper: CallKeeper? = null,
    private val hasPermission: (String) -> Boolean,
) {
    private val audioSwitch = DeviceSwitch(
        "audio", run,
        open = {
            audio != null && openAudio(audio) {
                mode == MediaOptions.Automatic && hasPermission(Manifest.permission.RECORD_AUDIO)
            }
        },
        close = { audio?.stop() },
    )
    private val cameraSwitch = cameraSwitch(camera, run)
    private val keeperSwitch = DeviceSwitch(
        "call service", run,
        open = { keeper != null && keeper.start() },
        close = { keeper?.stop() },
    )

    /** As [MediaController.request], for a call of any account; a [refresh] follows. */
    fun request(audio: Boolean, camera: Boolean) {
        if (audio) {
            audioSwitch.request()
            keeperSwitch.request()
        }
        if (camera) cameraSwitch.request()
    }

    /** [activeCalls] is how many calls, over all accounts, are active now. */
    fun update(activeCalls: Int) = refresh { activeCalls }

    /**
     * Like [update], with the count, and whether a call has [video] to send, read when each device follows them: the
     * last time reads the newest, so no device stays on after the last call. Returns what completes when each device
     * has followed.
     */
    fun refresh(video: () -> Boolean = { false }, activeCalls: () -> Int): List<Deferred<Unit>> = listOf(
        cameraSwitch.refresh {
            mode == MediaOptions.Automatic && camera != null && video() && hasPermission(Manifest.permission.CAMERA)
        },
        audioSwitch.refresh { mode != MediaOptions.Custom && audio != null && activeCalls() > 0 },
        keeperSwitch.refresh { keeper != null && activeCalls() > 0 },
    )

    /** The Bridge's audio: played while the speaker runs. */
    fun play(samples: ShortArray, sampleRate: Int) {
        if (audioSwitch.isOpen) audio?.play(samples, sampleRate)
    }

    fun stopAll() = update(activeCalls = 0)
}
