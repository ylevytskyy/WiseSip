package org.wisesip

import java.nio.ByteBuffer
import java.util.Collections
import java.util.WeakHashMap
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.emptyFlow
import org.wisesip.internal.CallSnapshot
import org.wisesip.internal.CoreBridge
import org.wisesip.internal.CoreEvent

/** The core of a preview phone: it does nothing and hands every command to [record] as one line of text. */
private class PreviewCore(private val record: (String) -> Unit) : CoreBridge {
    override val events: Flow<CoreEvent> = emptyFlow()
    override var onAudio: ((call: Long, samples: ShortArray, sampleRate: Int) -> Unit)? = null
    val ids = AtomicLong(1)

    override fun dial(target: String, video: Boolean): Long = ids.getAndIncrement().also { record("dial $target $video") }
    override fun answer(call: Long, video: Boolean) = record("answer $call $video")
    override fun decline(call: Long) = record("decline $call")
    override fun hangUp(call: Long) = record("hangUp $call")
    override fun hold(call: Long) = record("hold $call")
    override fun resume(call: Long) = record("resume $call")
    override fun sendDtmf(call: Long, digits: String) = record("dtmf $call $digits")
    override fun setMuted(muted: Boolean) = record("setMuted $muted")
    override fun setCameraEnabled(enabled: Boolean) = record("setCameraEnabled $enabled")
    override fun setInputs(audio: Int, video: Int) = record("setInputs $audio $video")
    override suspend fun stats(call: Long): CallStats? = null
    override fun pushAudio(samples: ShortArray, frames: Int, sampleRate: Int, channels: Int) = Unit
    override fun pushVideo(
        format: Int, width: Int, height: Int, rotation: Int,
        plane0: ByteBuffer, stride0: Int, plane1: ByteBuffer?, stride1: Int, plane2: ByteBuffer?, stride2: Int,
    ) = Unit

    override fun requestStop() = Unit
    override suspend fun stop() = Unit
}

private val previewCores: MutableMap<Phone, PreviewCore> = Collections.synchronizedMap(WeakHashMap())

/**
 * A phone on a core that does nothing and never registers: for Compose previews and UI tests. Each
 * command the phone or its calls give the core ("setMuted true", "hold 1", "dtmf 1 5", "hangUp 1"...)
 * is handed to [record].
 */
fun Phone.Companion.preview(record: (String) -> Unit = {}): Phone {
    val core = PreviewCore(record)
    return Phone(MediaOptions.Custom, null, core, Dispatchers.Unconfined).also { previewCores[it] = core }
}

/**
 * A call of a phone made by [Phone.Companion.preview], in the state given (the call is not in [Phone.calls]).
 * Its commands go to the phone's recorder.
 */
fun Phone.previewCall(
    state: CallState = CallState.Active,
    video: Boolean = false,
    held: Boolean = false,
    remoteHeld: Boolean = false,
    remote: String = "2003",
    direction: Direction = if (state == CallState.Incoming) Direction.Incoming else Direction.Outgoing,
): Call {
    val core = previewCores[this] ?: throw PhoneException(PhoneError.InvalidArgument)
    val id = core.ids.getAndIncrement()
    val answered = state == CallState.Active || state is CallState.Ended
    return Call(id, direction, remote, "", video, core).also {
        it.update(CallSnapshot(id, direction, state, video, held, remoteHeld, answered, remote, ""))
    }
}
