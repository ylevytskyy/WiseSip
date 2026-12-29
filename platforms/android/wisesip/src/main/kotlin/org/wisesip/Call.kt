package org.wisesip

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.ExperimentalForInheritanceCoroutinesApi
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.FlowCollector
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import org.wisesip.internal.CallSnapshot
import org.wisesip.internal.CoreBridge
import org.wisesip.internal.PathChange
import org.wisesip.media.VideoFrame

/**
 * One call of a [Phone]. The state flows follow what the Core reports; the commands throw
 * [PhoneException] when the Core refuses them.
 */
class Call internal constructor(
    val id: Long,
    val direction: Direction,
    val remote: String,
    sipCallId: String,
    video: Boolean,
    private val core: CoreBridge,
    /** The account of the phone this call belongs to; null for a phone made on a fake Core. */
    val account: Account? = null,
    /** Which [Accounts] the phone of this call was made by, also once it is removed; null for none. */
    internal val home: Any? = null,
    /** Called once the Core has accepted a hang-up; it must not wait nor take a lock, as a callback may hang up. */
    private val hungUp: () -> Unit = {},
    /** Called just before the Core is asked to resume; as [hungUp], it must not wait. */
    private val resuming: () -> Unit = {},
) {
    /** The Call-ID header of the call's INVITE; empty until the Core's event for the call tells it. */
    @Volatile
    var sipCallId: String = sipCallId
        private set

    private val mutableState = MutableStateFlow<CallState>(
        if (direction == Direction.Incoming) CallState.Incoming else CallState.Calling,
    )
    private val mutableHasVideo = MutableStateFlow(video)
    private val mutableOnHold = MutableStateFlow(false)
    private val mutableRemoteOnHold = MutableStateFlow(false)
    private val mutableAudioPath = MutableStateFlow(MediaPath.Normal)
    private val mutableVideoPath = MutableStateFlow(MediaPath.Normal)
    private val modeCell = ModeCell()

    /** True once the call has been active; set before [state] shows it. */
    @Volatile
    private var answered = false

    private val mutableFrames = MutableSharedFlow<VideoFrame>(replay = 1, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    private val frameLock = Any()
    private var latestFrame: VideoFrame? = null
    private var framesClosed = false

    /**
     * The newest picture of the remote video (replay 1). The call owns the frames: each is closed
     * when the next arrives and when the call ends, so copy it while you handle it. A collector that runs on the
     * Core's video thread (`Dispatchers.Unconfined`) is inside a callback, so it must do nothing that [Phone.onAudio]
     * must not do: no [Phone.startCall] and no waiting.
     */
    val videoFrames: SharedFlow<VideoFrame> get() = mutableFrames

    /** Written under the phone's lock. A collector that runs inline must not block or wait: see [Phone.calls]. */
    val state: StateFlow<CallState> get() = mutableState

    /** A collector that runs inline must not block or wait: see [Phone.calls]. */
    val hasVideo: StateFlow<Boolean> get() = mutableHasVideo

    /** A collector that runs inline must not block or wait: see [Phone.calls]. */
    val isOnHold: StateFlow<Boolean> get() = mutableOnHold

    /** A collector that runs inline must not block or wait: see [Phone.calls]. */
    val isRemoteOnHold: StateFlow<Boolean> get() = mutableRemoteOnHold

    /**
     * The way of the audio; [MediaPath.Normal] again when there is one after an interruption or a failure. A collector that
     * runs inline must not block or wait: see [Phone.calls].
     */
    val audioPath: StateFlow<MediaPath> get() = mutableAudioPath

    /** The same for the pictures, which have a way of their own. */
    val videoPath: StateFlow<MediaPath> get() = mutableVideoPath

    /**
     * What the Bridge does with this call's audio; [Accounts.Mode.Idle] for a call of a phone with no Bridge. At the
     * call's end it is written on the phone's event thread. A collector that runs inline must not block or wait: see
     * [Phone.calls].
     */
    val mode: StateFlow<Accounts.Mode> get() = modeCell.flow

    /** The mode [Accounts] has decided for this call; read and written under the [Accounts] lock only. [mode] follows it in the same order. */
    internal var decidedMode = Accounts.Mode.Idle

    /**
     * The call is on its way to its end: the Core has accepted a hang-up (its ended state can take 2 s, with a far end
     * that is silent), or has told its end.
     */
    @Volatile
    internal var isDoneWithDevices = false

    /** Whether the microphone, the speaker and, with video, the camera are for this call. */
    internal val usesDevices: Boolean
        get() = mutableState.value == CallState.Active && !isDoneWithDevices

    /** Whether the far end gets pictures, as far as is known here: it has video, and neither SIP nor the Bridge holds it. */
    internal val getsPictures: Boolean
        get() = usesDevices && hasVideo.value && !isOnHold.value && mode.value != Accounts.Mode.Held

    /** Whether this is a call of the phone that runs on [other]. */
    internal fun isOn(other: CoreBridge) = core === other

    /** Set, under the [Accounts] lock, when the call is about to show [CallState.Ended]: it takes no mode any more. */
    @Volatile
    internal var isEnding = false
        private set

    /**
     * The call is about to end (under the [Accounts] lock): it takes no mode any more. True when its decided mode
     * was not idle, so the app is told it went idle.
     */
    internal fun beginEnding(): Boolean {
        isEnding = true
        val was = decidedMode
        decidedMode = Accounts.Mode.Idle
        return was != Accounts.Mode.Idle
    }

    /** Shows [mode] in [mode]'s flow, unless the call has finished ending. No lock is taken. */
    internal fun publishMode(mode: Accounts.Mode) = modeCell.publish(mode)

    /** Makes the mode idle for good; the caller then shows the ended state. No lock is taken. */
    internal fun finishEnding() = modeCell.close()

    fun answer(video: Boolean = true) = core.answer(id, video)
    fun decline() = core.decline(id)
    /**
     * Ends the call. Once the Core has accepted it the devices close, if no other call needs them, and the shared
     * camera's next picture is not for this call. It waits for nothing, as a callback may call it: so a picture that
     * was being pushed at that moment can still be handed to the Core after it returns.
     */
    fun hangUp() {
        core.hangUp(id)
        isDoneWithDevices = true
        hungUp()
    }
    fun hold() = core.hold(id)
    fun resume() {
        resuming()
        core.resume(id)
    }
    fun sendDtmf(digits: String) = core.sendDtmf(id, digits)

    /** The counters of the call; null when the Core refuses (the call is not answered, or is over). */
    suspend fun stats(): CallStats? = core.stats(id)

    /**
     * Returns when the call is active (also when it has been and is over since); throws
     * [CallFailedException] when it ends without having been answered.
     */
    suspend fun awaitConnected() {
        val reached = mutableState.first { it is CallState.Active || it is CallState.Ended }
        if (reached is CallState.Ended && !answered) throw CallFailedException(reached.end)
    }

    /** Returns how the call ended, at once when it is over already. */
    suspend fun awaitEnded(): CallEnd =
        (mutableState.first { it is CallState.Ended } as CallState.Ended).end

    /** A picture from the Core's video thread: replaces the newest one and closes the one it replaces. */
    internal fun deliver(frame: VideoFrame) {
        synchronized(frameLock) {
            if (framesClosed) {
                frame.close()
                return
            }
            latestFrame?.close()
            latestFrame = frame
            mutableFrames.tryEmit(frame)
        }
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    private fun closeFrames() {
        synchronized(frameLock) {
            framesClosed = true
            mutableFrames.resetReplayCache()
            latestFrame?.close()
            latestFrame = null
        }
    }

    /** Takes what the Core says now, [path] about the way of one stream. Called by the phone, one thread at a time. */
    internal fun update(snapshot: CallSnapshot, path: PathChange? = null) {
        if (mutableState.value is CallState.Ended) return
        if (path != null) (if (path.isAudio) mutableAudioPath else mutableVideoPath).value = path.path
        if (snapshot.sipCallId.isNotEmpty()) sipCallId = snapshot.sipCallId
        if (snapshot.answered) answered = true
        mutableHasVideo.value = snapshot.video
        mutableOnHold.value = snapshot.held
        mutableRemoteOnHold.value = snapshot.remoteHeld
        mutableState.value = snapshot.state
        if (snapshot.state is CallState.Ended) closeFrames()
    }
}

/**
 * The mode of one call and whether it is closed, as one atomic value, so that no write can follow the closing one
 * and no lock is held while a collector of [flow] runs. Each state is a new [Snapshot], compared by identity: a write
 * made from a state read before the close fails even when the close changed no mode (the ABA case).
 */
internal class ModeCell {
    /** One state; no [equals], so two states are never the same. */
    class Snapshot internal constructor(val mode: Accounts.Mode, val closed: Boolean)

    private val state = MutableStateFlow(Snapshot(Accounts.Mode.Idle, false))

    /** The public mode flow: the mode of the newest state, each mode once. */
    val flow: StateFlow<Accounts.Mode> = ModeFlow(state)

    fun read(): Snapshot = state.value

    /** Writes [mode] if the state is still [seen] and [seen] is open; false when something changed it, or it is closed. */
    fun tryWrite(seen: Snapshot, mode: Accounts.Mode): Boolean =
        !seen.closed && state.compareAndSet(seen, Snapshot(mode, false))

    /** Shows [mode] unless the cell is closed. */
    fun publish(mode: Accounts.Mode) {
        while (true) {
            val seen = read()
            if (seen.closed || seen.mode == mode) return
            if (tryWrite(seen, mode)) return
        }
    }

    /** Idle, for good: every later [publish] does nothing. */
    fun close() {
        while (true) {
            val seen = read()
            if (seen.closed) return
            if (state.compareAndSet(seen, Snapshot(Accounts.Mode.Idle, true))) return
        }
    }
}

@OptIn(ExperimentalForInheritanceCoroutinesApi::class)
private class ModeFlow(private val state: StateFlow<ModeCell.Snapshot>) : StateFlow<Accounts.Mode> {
    override val value: Accounts.Mode get() = state.value.mode
    override val replayCache: List<Accounts.Mode> get() = listOf(value)

    override suspend fun collect(collector: FlowCollector<Accounts.Mode>): Nothing {
        var last: Accounts.Mode? = null
        state.collect(
            object : FlowCollector<ModeCell.Snapshot> {
                override suspend fun emit(value: ModeCell.Snapshot) {
                    if (value.mode != last) {
                        last = value.mode
                        collector.emit(value.mode)
                    }
                }
            },
        )
    }
}
