package org.wisesip

import java.nio.ByteBuffer
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.receiveAsFlow
import org.wisesip.internal.BridgeCore
import org.wisesip.internal.CallSnapshot
import org.wisesip.internal.CoreBridge
import org.wisesip.internal.CoreEvent

/**
 * A [CoreBridge] a test drives by hand: [send] puts an event on the phone's flow, every command
 * is recorded in [commands], and [refuseWith] makes the next commands throw.
 */
internal class FakeCore : CoreBridge {
    private val channel = Channel<CoreEvent>(Channel.UNLIMITED)
    private val stopped = CompletableDeferred<Unit>()

    override val events: Flow<CoreEvent> = channel.receiveAsFlow()
    override var onAudio: ((call: Long, samples: ShortArray, sampleRate: Int) -> Unit)? = null

    /** What [org.wisesip.internal.BridgeCore] events name this phone by; a test sets it. */
    override var phoneKey: Long = 0L

    val commands = CopyOnWriteArrayList<String>()

    /** While set, every command throws [PhoneException] with it. */
    @Volatile
    var refuseWith: PhoneError? = null

    /** The id the next [dial] returns. */
    @Volatile
    var nextCallId = 1L

    /** Runs inside [dial] with the new id before it returns: a test sends the created event there. */
    @Volatile
    var duringDial: ((Long) -> Unit)? = null

    /** The id the next [sendMessage] returns. */
    @Volatile
    var nextMessageId = 1L

    /** Runs inside [sendMessage] with the new id before it returns: a test sends the outcome there. */
    @Volatile
    var duringSend: ((Long) -> Unit)? = null

    fun send(event: CoreEvent) {
        channel.trySend(event)
    }

    fun send(call: CallSnapshot) = send(CoreEvent.CallChanged(call))

    private fun record(command: String) {
        commands += command
        refuseWith?.let { throw PhoneException(it) }
    }

    override fun dial(target: String, video: Boolean): Long {
        record("dial $target $video")
        val id = nextCallId++
        duringDial?.invoke(id)
        return id
    }

    override fun sendMessage(target: String, contentType: String, body: ByteArray): Long {
        record("sendMessage $target $contentType ${body.size}")
        val id = nextMessageId++
        duringSend?.invoke(id)
        return id
    }

    override fun answer(call: Long, video: Boolean) = record("answer $call $video")
    override fun decline(call: Long) = record("decline $call")
    override fun hangUp(call: Long) = record("hangUp $call")
    override fun hold(call: Long) = record("hold $call")
    override fun resume(call: Long) = record("resume $call")
    override fun sendDtmf(call: Long, digits: String) = record("dtmf $call $digits")
    override fun setMuted(muted: Boolean) = record("setMuted $muted")
    override fun setCameraEnabled(enabled: Boolean) = record("setCameraEnabled $enabled")
    override fun setInputs(audio: Int, video: Int) = record("setInputs $audio $video")

    override suspend fun stats(call: Long): CallStats? {
        record("stats $call")
        return null
    }

    override fun pushAudio(samples: ShortArray, frames: Int, sampleRate: Int, channels: Int) =
        record("pushAudio $frames $sampleRate $channels")

    override fun pushVideo(
        format: Int, width: Int, height: Int, rotation: Int,
        plane0: ByteBuffer, stride0: Int, plane1: ByteBuffer?, stride1: Int, plane2: ByteBuffer?, stride2: Int,
    ) = record("pushVideo $format $width $height $rotation")

    override fun post(event: CoreEvent): Boolean = channel.trySend(event).isSuccess

    override fun withKey(command: (Long) -> Unit) {
        if (stopped.isCompleted) throw PhoneException(PhoneError.Stopped)
        command(phoneKey)
    }

    override fun requestStop() {
        if (stopped.complete(Unit)) {
            commands += "stop"
            channel.trySend(CoreEvent.Stopped)
            channel.close()
        }
    }

    override suspend fun stop() {
        requestStop()
        stopped.await()
    }
}

/** A [BridgeCore] a test drives by hand: [emitMode] is the Bridge telling a leg's mode, every command is in [commands]. */
internal class FakeBridgeCore : BridgeCore {
    override val handle: Long = 77L
    override fun <T> withHandle(command: (Long) -> T): T = command(handle)
    override var onAudio: ((samples: ShortArray, sampleRate: Int) -> Unit)? = null
    override var onMode: ((phone: Long, mode: Int) -> Unit)? = null

    val commands = CopyOnWriteArrayList<String>()

    /** The routing commands with the calls they name, as "focus 100:1". */
    val named = CopyOnWriteArrayList<String>()

    /** While set, every command throws [PhoneException] with it. */
    @Volatile
    var refuseWith: PhoneError? = null

    /** Set by [stop]: the phones' cores that had stopped by then. */
    @Volatile
    var stoppedPhonesWhenStopped: Int = -1
    var phoneCores: List<FakeCore> = emptyList()

    fun emitMode(phone: Long, mode: Int) = onMode?.invoke(phone, mode)

    private fun record(command: String) {
        commands += command
        refuseWith?.let { throw PhoneException(it) }
    }

    override fun pushAudio(samples: ShortArray, frames: Int, sampleRate: Int, channels: Int) =
        record("pushAudio $frames $sampleRate $channels")
    private fun route(command: String, phones: List<Long>, calls: List<Long>) {
        named += "$command " + phones.zip(calls).joinToString(",") { (phone, call) -> "$phone:$call" }
        record("$command " + phones.joinToString(","))
    }

    override fun focus(phone: Long, call: Long) = route("focus", listOf(phone), listOf(call))
    override fun hold(phone: Long, call: Long) = route("hold", listOf(phone), listOf(call))
    override fun split(phone: Long, call: Long) = route("split", listOf(phone), listOf(call))
    override fun merge(phones: List<Long>, calls: List<Long>) = route("merge", phones, calls)

    override fun stop() {
        stoppedPhonesWhenStopped = phoneCores.count { "stop" in it.commands }
        record("stop")
    }
}

internal fun snapshot(
    id: Long = 1,
    direction: Direction = Direction.Incoming,
    state: CallState = CallState.Incoming,
    video: Boolean = false,
    held: Boolean = false,
    remoteHeld: Boolean = false,
    answered: Boolean = false,
    remote: String = "sip:2003@test",
    sipCallId: String = "",
) = CallSnapshot(id, direction, state, video, held, remoteHeld, answered, remote, sipCallId)

internal fun end(kind: CallEndKind, sipStatus: Int? = null) = CallEnd(kind, sipStatus, "", "")
