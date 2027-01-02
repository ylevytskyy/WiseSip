package org.wisesip.internal

import java.nio.ByteBuffer
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.thread
import kotlin.concurrent.withLock
import kotlin.coroutines.CoroutineContext
import kotlin.coroutines.EmptyCoroutineContext
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.withContext
import org.wisesip.Account
import org.wisesip.CallEnd
import org.wisesip.CallEndKind
import org.wisesip.CallStats
import org.wisesip.CallState
import org.wisesip.Direction
import org.wisesip.EndToEnd
import org.wisesip.IceServer
import org.wisesip.IncomingMessage
import org.wisesip.MediaPath
import org.wisesip.MessageEvent
import org.wisesip.MessageId
import org.wisesip.PhoneError
import org.wisesip.PhoneException
import org.wisesip.Registration
import org.wisesip.requireDirect

/** A call as the Core reports it: the whole picture each time, not a delta. */
internal data class CallSnapshot(
    val id: Long,
    val direction: Direction,
    val state: CallState,
    val video: Boolean,
    val held: Boolean,
    val remoteHeld: Boolean,
    val answered: Boolean,
    val remote: String,
    val sipCallId: String,
)

/** The audio (or else the video) of a call now goes the way [path]. */
internal data class PathChange(val isAudio: Boolean, val path: MediaPath)

/** What a phone reports, in the order the Core gave it. */
internal sealed interface CoreEvent {
    data class RegistrationChanged(val registration: Registration) : CoreEvent
    /** [path]: what the Core said about the way of one of the call's streams; null for a change of another kind. */
    data class CallChanged(val call: CallSnapshot, val path: PathChange? = null) : CoreEvent

    /**
     * The far end took the message [id] that [CoreBridge.sendMessage] gave; [status] is its 2xx. [encrypted]: the PBX
     * took the end-to-end text [id] that [CoreBridge.e2eSendText] gave (the Core counts the two kinds of id apart).
     */
    data class MessageSent(val id: Long, val status: Int, val encrypted: Boolean = false) : CoreEvent

    /** The message [id] did not go or was not taken; [status] is the refusal, null when there was none. */
    data class MessageFailed(val id: Long, val status: Int?, val reason: String, val encrypted: Boolean = false) : CoreEvent

    /** A plain message, or a decrypted end-to-end text, arrived. */
    data class MessageReceived(val message: IncomingMessage) : CoreEvent

    /** An end-to-end event that the phone hands on as it is: delivered, trusted, key changed, undecryptable, save failed. */
    data class EndToEndEvent(val event: MessageEvent) : CoreEvent

    /** The Bridge's mode of the phone, put in by [CoreBridge.post] (0 to 3, as in [BridgeCore.onMode]). */
    data class BridgeMode(val mode: Int) : CoreEvent

    /** The last event: nothing follows it, and [CoreBridge.events] finishes. */
    data object Stopped : CoreEvent
}

/**
 * The Core as the session layer uses it. [NativeCoreBridge] is the real one; tests use a fake.
 * Every command may be called from any thread, also while the phone stops; a command refused by
 * the Core, or issued after the phone's handle is gone, throws [PhoneException].
 */
internal interface CoreBridge {
    /** The phone's events, once; finishes after [CoreEvent.Stopped]. Has one collector. */
    val events: Flow<CoreEvent>

    /**
     * What the Bridge's events name this phone by (the Core's phone pointer); 0 for a phone that
     * has none (a fake, or a phone stopped).
     */
    val phoneKey: Long get() = 0L

    /**
     * Runs [command], one or more native calls, with [phoneKey], and keeps the phone from being freed until it
     * returns. Throws [PhoneError.Stopped], without running it, once a stop has begun; it never waits, so the keys
     * of several phones, or one twice, can be nested in any order. Never for app code.
     */
    fun withKey(command: (Long) -> Unit) = command(phoneKey)

    /** Puts [event] into [events] after everything there; false when nothing more goes in (the phone has stopped). */
    fun post(event: CoreEvent): Boolean = false

    /** Received audio, on the Core's audio thread; the array is the receiver's to keep. */
    var onAudio: ((call: Long, samples: ShortArray, sampleRate: Int) -> Unit)?

    /**
     * A decoded picture, on the Core's video thread; the frame handle is valid during the callback only
     * (retain it with [org.wisesip.media.VideoFrame]). A bridge without video never calls it.
     */
    var onVideo: ((call: Long, frame: Long) -> Unit)?
        get() = null
        set(_) {}

    /** Returns the call id. The call's created event may arrive before this returns. */
    fun dial(target: String, video: Boolean): Long

    /**
     * Sends a SIP MESSAGE; returns its id, which one [CoreEvent.MessageSent] or [CoreEvent.MessageFailed] carries (it may
     * arrive before this returns). A core that sends no messages refuses with [PhoneError.Unsupported].
     */
    fun sendMessage(target: String, contentType: String, body: ByteArray): Long =
        throw PhoneException(PhoneError.Unsupported)

    /** Replaces the ICE servers for the calls after it. A core without them refuses with [PhoneError.Unsupported]. */
    fun setIceServers(servers: List<IceServer>): Unit = throw PhoneException(PhoneError.Unsupported)

    /**
     * The end-to-end commands; a core without them refuses with [PhoneError.Unsupported]. Each waits for the app's save
     * of the state its change makes, so none runs on a thread of the Core. [e2eSendText] returns the text's id, which
     * [CoreEvent.MessageSent] or [CoreEvent.MessageFailed] with `encrypted` carries (it may arrive before this returns).
     */
    fun e2eSendText(to: String, text: String): Long = throw PhoneException(PhoneError.Unsupported)
    fun e2eAcceptIdentity(peer: String, safetyNumber: String): Unit = throw PhoneException(PhoneError.Unsupported)
    fun e2eRejectIdentity(peer: String, safetyNumber: String): Unit = throw PhoneException(PhoneError.Unsupported)
    fun e2eSafetyNumber(peer: String): String = throw PhoneException(PhoneError.Unsupported)
    fun e2eExport(): ByteArray = throw PhoneException(PhoneError.Unsupported)
    fun answer(call: Long, video: Boolean)
    fun decline(call: Long)
    fun hangUp(call: Long)
    fun hold(call: Long)
    fun resume(call: Long)
    fun sendDtmf(call: Long, digits: String)
    fun setMuted(muted: Boolean)
    fun setCameraEnabled(enabled: Boolean)

    /** [audio]: 0 the feed, 1 the tone, 2 silence. [video]: 0 the feed, 1 the synthetic camera. */
    fun setInputs(audio: Int, video: Int)

    /** Null when the Core refuses (no such call, not answered yet, stopped). */
    suspend fun stats(call: Long): CallStats?

    fun pushAudio(samples: ShortArray, frames: Int, sampleRate: Int, channels: Int)

    @Suppress("LongParameterList")
    fun pushVideo(
        format: Int,
        width: Int,
        height: Int,
        rotation: Int,
        plane0: ByteBuffer,
        stride0: Int,
        plane1: ByteBuffer?,
        stride1: Int,
        plane2: ByteBuffer?,
        stride2: Int,
    )

    /**
     * Starts stopping and returns at once; a second call does nothing. Throws [IllegalStateException] when no thread can
     * be had for it: the phone still runs then, whoever waits for this try gets the same, and the next call tries again.
     */
    fun requestStop()

    /**
     * Stops (if nobody has) and suspends until the stopped event has been delivered. Throws [PhoneException] when the
     * Core refuses the stop, which it does only inside a callback, where no stop of this SDK runs, and what
     * [requestStop] throws.
     */
    suspend fun stop()
}

/**
 * The Bridge as [org.wisesip.Accounts] uses it: the one audio hub of its phones. [NativeBridgeCore] is
 * the real one; tests use a fake. A command refused by the Core, or issued after the Bridge is gone,
 * throws [PhoneException].
 */
internal interface BridgeCore {
    /** The Core's pointer of the Bridge; 0 while it stops and after. Only a name: a phone is started with [withHandle]. */
    val handle: Long

    /**
     * Runs [command], which starts a phone on the Bridge, with its pointer, and keeps the Bridge from being freed until
     * it returns. Throws [PhoneError.Stopped], without running it, once a stop has begun: the pointer is never 0.
     */
    fun <T> withHandle(command: (Long) -> T): T

    /** The Bridge's speaker, mono, on the Core's events thread; the array is the receiver's to keep. */
    var onAudio: ((samples: ShortArray, sampleRate: Int) -> Unit)?

    /** The leg of [phone] (its [CoreBridge.phoneKey]) is now in [mode] (0 to 3: idle, held, private, merged). */
    var onMode: ((phone: Long, mode: Int) -> Unit)?

    fun pushAudio(samples: ShortArray, frames: Int, sampleRate: Int, channels: Int)

    /** The routing commands name a call of their phone: `NoSuchCall` when it is not the Core's current one. */
    fun focus(phone: Long, call: Long)
    fun hold(phone: Long, call: Long)
    fun split(phone: Long, call: Long)

    /** [calls] has the call of each of [phones], at the same place. */
    fun merge(phones: List<Long>, calls: List<Long>)

    /** Frees the Bridge; throws [PhoneError.WrongState] while a phone that names it is not stopped. */
    fun stop()
}

/**
 * A native pointer and the commands in flight with it. A stop lets no new command in, waits for those in flight and
 * then frees the pointer with no lock held: the native stop, and the call statistics, wait for a running callback,
 * and that callback may issue a command, which is refused at once and never waits.
 */
internal class NativeHandle {
    private val lock = ReentrantLock()
    private val idle = lock.newCondition()
    private var pointer = 0L
    private var users = 0
    private var closing = false

    /** The pointer; 0 before [open], while a stop runs and after it. Only a name: use it for a native call inside [use]. */
    val value: Long get() = lock.withLock { if (closing) 0L else pointer }

    fun open(value: Long) = lock.withLock { pointer = value }

    /** Runs [command] with the pointer, which is not freed until it returns; [PhoneError.Stopped] once a stop has begun. */
    inline fun <T> use(command: (Long) -> T): T {
        val taken = enter()
        try {
            return command(taken)
        } finally {
            leave()
        }
    }

    fun enter(): Long = lock.withLock {
        if (closing || pointer == 0L) throw PhoneException(PhoneError.Stopped)
        users++
        pointer
    }

    fun leave() = lock.withLock {
        if (--users == 0) idle.signalAll()
    }

    /**
     * Lets no command in any more and waits for those in flight. Returns the pointer for the caller to free, with
     * [freed] or [reopen] to follow; 0 when there is none or another stop has it.
     */
    fun close(): Long = lock.withLock {
        if (closing || pointer == 0L) return 0L
        closing = true
        while (users > 0) idle.awaitUninterruptibly()
        pointer
    }

    fun freed() = lock.withLock { pointer = 0L }

    /** The native stop was refused: commands are let in again and a stop can be tried again. */
    fun reopen() = lock.withLock { closing = false }
}

/** The real Bridge, through [Native]; every command and the stop go through a [NativeHandle]. */
internal class NativeBridgeCore private constructor() : BridgeCore {
    private val native = NativeHandle()

    @Volatile
    override var onAudio: ((samples: ShortArray, sampleRate: Int) -> Unit)? = null

    @Volatile
    override var onMode: ((phone: Long, mode: Int) -> Unit)? = null

    override val handle: Long get() = native.value

    override fun <T> withHandle(command: (Long) -> T): T = native.use(command)

    private val listener = object : NativeBridgeListener {
        override fun onAudio(samples: ShortArray, sampleRate: Int) {
            this@NativeBridgeCore.onAudio?.invoke(samples, sampleRate)
        }

        override fun onMode(phone: Long, mode: Int) {
            this@NativeBridgeCore.onMode?.invoke(phone, mode)
        }
    }

    private inline fun <T> withBridge(command: (Long) -> T): T = native.use(command)

    private fun check(status: Int) {
        if (status != 0) throw PhoneException(PhoneError.ofStatus(status))
    }

    override fun pushAudio(samples: ShortArray, frames: Int, sampleRate: Int, channels: Int) =
        withBridge { check(Native.bridgePushAudio(it, samples, frames, sampleRate, channels)) }

    override fun focus(phone: Long, call: Long) = withBridge { check(Native.bridgeFocusCall(it, phone, call)) }
    override fun hold(phone: Long, call: Long) = withBridge { check(Native.bridgeHoldCall(it, phone, call)) }
    override fun split(phone: Long, call: Long) = withBridge { check(Native.bridgeSplitCall(it, phone, call)) }
    override fun merge(phones: List<Long>, calls: List<Long>) =
        withBridge { check(Native.bridgeMergeCalls(it, phones.toLongArray(), calls.toLongArray())) }

    override fun stop() {
        val bridge = native.close()
        if (bridge == 0L) return
        var freed = false
        try {
            check(Native.bridgeStop(bridge))
            freed = true
        } finally {
            if (freed) native.freed() else native.reopen()
        }
    }

    internal companion object {
        /** Starts a Bridge; throws [PhoneException] when the Core refuses. */
        fun start(playbackRate: Int, toneHz: Int): NativeBridgeCore {
            val bridge = NativeBridgeCore()
            try {
                val handle = Native.bridgeStart(playbackRate, toneHz, bridge.listener)
                bridge.native.open(handle)
            } catch (e: NativeException) {
                throw PhoneException(PhoneError.ofStatus(e.status))
            }
            return bridge
        }
    }
}

/**
 * Runs each piece of work on a new thread, so it waits for nothing: not for a thread of a pool that the app keeps busy,
 * and not for another one that hangs, however many there are. It is never a thread of the Core's, where a stop is
 * refused. For work that is rare and may block, as the native stop of a phone: one piece, so one thread, a phone.
 * A dispatch throws an [OutOfMemoryError] when the thread cannot be made.
 */
internal object OwnThread : CoroutineDispatcher() {
    override fun dispatch(context: CoroutineContext, block: Runnable) {
        thread(isDaemon = true, name = "wisesip-stop") { block.run() }
    }
}

/** The `media_encryption` and `key_exchange` of the C ABI's `WsPhoneConfig`. */
internal data class EncryptionCodes(val mediaEncryption: Int, val keyExchange: Int)

internal val Account.encryptionCodes get() = EncryptionCodes(mediaEncryption.code, keyExchange.code)

/** ICE servers as [Native] takes them: one element of each array for a server. */
internal class IceArrays(servers: List<IceServer>) {
    val kinds = IntArray(servers.size) { servers[it].kind.code }
    val hosts = Array(servers.size) { servers[it].host }
    val ports = IntArray(servers.size) { servers[it].port }
    val users = Array(servers.size) { servers[it].user }
    val passwords = Array(servers.size) { servers[it].password }
}

/** What an event of a call says about the way of a stream: [change] is a `WS_CHANGE_*`, [iceStream] a `WS_STREAM_*`. */
internal fun pathChangeOf(change: Int, iceStream: Int): PathChange? {
    val path = when (change) {
        10 -> MediaPath.Interrupted
        11 -> MediaPath.Failed
        12 -> MediaPath.Normal
        else -> return null
    }
    return when (iceStream) {
        1 -> PathChange(isAudio = true, path)
        2 -> PathChange(isAudio = false, path)
        else -> null
    }
}

/**
 * The real Core, through [Native].
 *
 * The listener runs on the Core's threads and only copies what it is given into an unlimited
 * channel: it never waits, never takes a lock, never calls the Core. The one exception is a new
 * end-to-end state, which it hands to the app's save there, before it returns (the ABI's rule:
 * the Core sends nothing that depends on the state until then); what the save throws is caught
 * and put into the channel as [MessageEvent.StateSaveFailed].
 *
 * The JNI library checks a phone handle against its registry and then calls the Core without a
 * lock, so a command that runs while the phone is stopped would reach a freed phone. Here every
 * command is counted by a [NativeHandle]; a stop waits for those in flight and then calls
 * `Native.phoneStop` with no lock held (it blocks until the stopped event was delivered). A command
 * that starts after the stop answers [PhoneError.Stopped] without calling [Native]. One stop
 * runs `Native.phoneStop`; every other stop waits for it. Only one for which no thread could be had, so that it
 * never began, is followed by another.
 */
internal class NativeCoreBridge private constructor(
    private val nativeStop: (Long) -> Int,
    private val stopOn: CoroutineDispatcher,
    /** The app's [EndToEnd.save]; null for a phone without end-to-end text. */
    private val save: ((ByteArray) -> Unit)?,
) : CoreBridge {
    override val phoneKey: Long get() = handle.value

    override fun withKey(command: (Long) -> Unit) = withPhone { phone ->
        if (stopping.get() != null) throw PhoneException(PhoneError.Stopped)
        command(phone)
    }

    override fun post(event: CoreEvent): Boolean = channel.trySend(event).isSuccess

    private val channel = Channel<CoreEvent>(Channel.UNLIMITED)

    /** One try to stop: [begun] is set once, by the work as it begins, or when it is certain that it never does. */
    private class Stop {
        val begun = AtomicBoolean(false)
        val result = CompletableDeferred<Unit>()
    }

    /** The stop that runs or has run, which no other ever follows; null before, and again when no thread could be had. */
    private val stopping = AtomicReference<Stop?>(null)

    /** True once the Core's stopped event is in the channel. */
    internal val stoppedEventSeen = AtomicBoolean(false)

    private val handle = NativeHandle()

    /** Tells the Core of the device's networks; null: the account does not ask for it. */
    @Volatile
    private var follower: NetworkFollower? = null

    @Volatile
    override var onAudio: ((call: Long, samples: ShortArray, sampleRate: Int) -> Unit)? = null

    @Volatile
    override var onVideo: ((call: Long, frame: Long) -> Unit)? = null

    override val events: Flow<CoreEvent> = channel.receiveAsFlow()

    private val listener = object : NativeListener {
        override fun onEvent(
            kind: Int, change: Int, regState: Int, regStatus: Int, regExpires: Int, regReason: String,
            callId: Long, direction: Int, state: Int, video: Boolean, held: Boolean, remoteHeld: Boolean,
            answered: Boolean, end: Int, sipStatus: Int, remote: String, reason: String, report: String,
            sipCallId: String, messageId: Long, from: String, displayName: String?, contentType: String,
            body: ByteArray?, date: String?, messageStatus: Int, messageReason: String, safetyNumber: String?,
            iceStream: Int,
        ) {
            val registration = registrationOf(regState, regStatus, regExpires, regReason)
            when (kind) {
                KIND_MESSAGE_SENT -> channel.trySend(CoreEvent.MessageSent(messageId, messageStatus))
                KIND_MESSAGE_FAILED ->
                    channel.trySend(CoreEvent.MessageFailed(messageId, messageStatus.takeIf { it != 0 }, messageReason))
                KIND_MESSAGE_RECEIVED -> channel.trySend(
                    CoreEvent.MessageReceived(
                        IncomingMessage(from, displayName, contentType, body ?: ByteArray(0), date, isEncrypted = false),
                    ),
                )
                KIND_E2E_TEXT -> channel.trySend(
                    CoreEvent.MessageReceived(
                        IncomingMessage(
                            from, displayName, contentType.ifEmpty { "text/plain; charset=UTF-8" }, body ?: ByteArray(0),
                            date, isEncrypted = true, senderMessageId = MessageId(messageId),
                        ),
                    ),
                )
                KIND_E2E_SENT -> channel.trySend(CoreEvent.MessageSent(messageId, messageStatus, encrypted = true))
                KIND_E2E_FAILED -> channel.trySend(
                    CoreEvent.MessageFailed(messageId, messageStatus.takeIf { it != 0 }, messageReason, encrypted = true),
                )
                KIND_E2E_DELIVERED -> raise(MessageEvent.Delivered(MessageId(messageId)))
                KIND_E2E_TRUSTED -> raise(MessageEvent.Trusted(from, safetyNumber.orEmpty()))
                KIND_E2E_KEY_CHANGED -> raise(MessageEvent.KeyChanged(from, safetyNumber.orEmpty()))
                KIND_E2E_UNDECRYPTABLE -> raise(MessageEvent.Undecryptable(from))
                KIND_E2E_STATE_CHANGED -> saveState(body)
                KIND_REGISTRATION -> channel.trySend(CoreEvent.RegistrationChanged(registration))
                KIND_CALL -> {
                    val callState = when (state) {
                        1 -> CallState.Calling
                        2 -> CallState.Ringing
                        3 -> CallState.Incoming
                        4 -> CallState.Active
                        5 -> CallState.Ended(CallEnd(CallEndKind.ofCode(end), sipStatus.takeIf { it > 0 }, reason, report))
                        else -> return
                    }
                    val callDirection = if (direction == 2) Direction.Incoming else Direction.Outgoing
                    channel.trySend(
                        CoreEvent.CallChanged(
                            CallSnapshot(
                                callId, callDirection, callState, video, held, remoteHeld, answered, remote, sipCallId,
                            ),
                            pathChangeOf(change, iceStream),
                        ),
                    )
                }
                KIND_STOPPED -> {
                    stoppedEventSeen.set(true)
                    channel.trySend(CoreEvent.RegistrationChanged(registration))
                    channel.trySend(CoreEvent.Stopped)
                    channel.close()
                }
            }
        }

        override fun onAudio(callId: Long, samples: ShortArray, sampleRate: Int) {
            onAudio?.invoke(callId, samples, sampleRate)
        }

        override fun onVideo(callId: Long, frame: Long) {
            onVideo?.invoke(callId, frame)
        }

        private fun raise(event: MessageEvent) {
            channel.trySend(CoreEvent.EndToEndEvent(event))
        }

        /** On the Core's thread, inside its callback: the app keeps [state] before the Core goes on. An empty one is never saved. */
        @Suppress("TooGenericExceptionCaught")
        private fun saveState(state: ByteArray?) {
            val save = save ?: return
            if (state == null || state.isEmpty()) return
            try {
                save(state)
            } catch (e: Throwable) { // anything the app's code throws is the app's to hear of, never the library's log
                raise(MessageEvent.StateSaveFailed(e))
            }
        }
    }

    private fun check(status: Int) {
        if (status != 0) throw PhoneException(PhoneError.ofStatus(status))
    }

    /** Runs [command] with the live handle, holding off any stop until it returns. */
    private inline fun <T> withPhone(command: (Long) -> T): T = handle.use(command)

    override fun dial(target: String, video: Boolean): Long = withPhone { phone ->
        try {
            Native.dial(phone, target, video)
        } catch (e: NativeException) {
            throw PhoneException(PhoneError.ofStatus(e.status))
        }
    }

    override fun sendMessage(target: String, contentType: String, body: ByteArray): Long = withPhone { phone ->
        try {
            Native.sendMessage(phone, target, contentType, body)
        } catch (e: NativeException) {
            throw PhoneException(PhoneError.ofStatus(e.status))
        }
    }

    override fun setIceServers(servers: List<IceServer>) {
        val all = IceArrays(servers)
        withPhone { check(Native.setIceServers(it, all.kinds, all.hosts, all.ports, all.users, all.passwords)) }
    }

    /** On a thread of the system, which nothing may throw into. */
    private fun networkChanged() {
        try {
            withPhone { Native.networkChanged(it) }
        } catch (_: PhoneException) {
            // The phone is stopped.
        }
    }

    override fun e2eSendText(to: String, text: String): Long = withPhone { phone ->
        try {
            Native.e2eSendText(phone, to, text)
        } catch (e: NativeException) {
            throw PhoneException(PhoneError.ofStatus(e.status))
        }
    }

    override fun e2eAcceptIdentity(peer: String, safetyNumber: String) =
        withPhone { check(Native.e2eAcceptIdentity(it, peer, safetyNumber)) }

    override fun e2eRejectIdentity(peer: String, safetyNumber: String) =
        withPhone { check(Native.e2eRejectIdentity(it, peer, safetyNumber)) }

    override fun e2eSafetyNumber(peer: String): String = withPhone { phone ->
        try {
            Native.e2eSafetyNumber(phone, peer)
        } catch (e: NativeException) {
            throw PhoneException(PhoneError.ofStatus(e.status))
        }
    }

    override fun e2eExport(): ByteArray = withPhone { phone ->
        try {
            Native.e2eExport(phone)
        } catch (e: NativeException) {
            throw PhoneException(PhoneError.ofStatus(e.status))
        }
    }

    override fun answer(call: Long, video: Boolean) = withPhone { check(Native.answer(it, call, video)) }
    override fun decline(call: Long) = withPhone { check(Native.decline(it, call)) }
    override fun hangUp(call: Long) = withPhone { check(Native.hangUp(it, call)) }
    override fun hold(call: Long) = withPhone { check(Native.resume(it, call)) }
    override fun resume(call: Long) = withPhone { check(Native.resume(it, call)) }
    override fun sendDtmf(call: Long, digits: String) = withPhone { check(Native.sendDtmf(it, call, digits)) }
    override fun setMuted(muted: Boolean) = withPhone { check(Native.setMuted(it, muted)) }
    override fun setCameraEnabled(enabled: Boolean) = withPhone { check(Native.setCameraEnabled(it, enabled)) }
    override fun setInputs(audio: Int, video: Int) = withPhone { check(Native.setInputs(it, audio, video)) }

    // The call may wait a few milliseconds for the phone's task, so it does not run on the caller's thread.
    override suspend fun stats(call: Long): CallStats? = withContext(Dispatchers.IO) {
        try {
            withPhone { Native.stats(it, call) }?.let(::statsOf)
        } catch (_: PhoneException) {
            null
        }
    }

    override fun pushAudio(samples: ShortArray, frames: Int, sampleRate: Int, channels: Int) =
        withPhone { check(Native.pushAudio(it, samples, frames, sampleRate, channels)) }

    override fun pushVideo(
        format: Int, width: Int, height: Int, rotation: Int,
        plane0: ByteBuffer, stride0: Int, plane1: ByteBuffer?, stride1: Int, plane2: ByteBuffer?, stride2: Int,
    ) {
        // A plane starts at the buffer's position and ends at its limit; the Core is given a view
        // of exactly that, and the caller's buffer is left as it was.
        val direct = Triple(
            plane0.requireDirect().slice(), plane1?.requireDirect()?.slice(), plane2?.requireDirect()?.slice(),
        )
        withPhone {
            check(
                Native.pushVideo(
                    it, format, width, height, rotation,
                    direct.first, stride0, direct.second, stride1, direct.third, stride2,
                ),
            )
        }
    }

    override fun requestStop() {
        beginStop()
    }

    override suspend fun stop() = beginStop().await()

    /** Begins the stop, or gives the one that has begun. Throws when no thread can be had for it, as do those that wait. */
    private fun beginStop(): Deferred<Unit> {
        follower?.close()
        val mine = Stop()
        while (!stopping.compareAndSet(null, mine)) stopping.get()?.let { return it.result }
        try {
            stopOn.dispatch(EmptyCoroutineContext) { if (mine.begun.compareAndSet(false, true)) runStop(mine.result) }
        } catch (e: Throwable) { // an OutOfMemoryError, as a thread cannot be made
            if (mine.begun.compareAndSet(false, true)) {
                val failure = IllegalStateException("no thread for the stop of the phone", e)
                // Before anyone is told, so that who tries again begins a new one.
                stopping.set(null)
                mine.result.completeExceptionally(failure)
                throw failure
            }
        }
        return mine.result
    }

    /** On a thread of its own ([OwnThread]): `Native.phoneStop` blocks until the stopped event was delivered. */
    private fun runStop(result: CompletableDeferred<Unit>) {
        val failure = try {
            val phone = handle.close()
            val status = if (phone != 0L) nativeStop(phone) else 0
            if (status != 0) PhoneException(PhoneError.ofStatus(status)) else null
        } catch (e: Throwable) {
            e
        }
        handle.freed()
        // The Core delivers the stopped event before the stop returns; if it did not (or the
        // stop failed), nothing is coming, and whoever collects the events must not wait for it.
        channel.close()
        if (failure == null) result.complete(Unit) else result.completeExceptionally(failure)
    }

    internal companion object {
        private const val KIND_REGISTRATION = 1
        private const val KIND_CALL = 2
        private const val KIND_STOPPED = 3
        private const val KIND_MESSAGE_SENT = 4
        private const val KIND_MESSAGE_FAILED = 5
        private const val KIND_MESSAGE_RECEIVED = 6
        private const val KIND_E2E_TEXT = 7
        private const val KIND_E2E_SENT = 8
        private const val KIND_E2E_DELIVERED = 9
        private const val KIND_E2E_FAILED = 10
        private const val KIND_E2E_TRUSTED = 11
        private const val KIND_E2E_KEY_CHANGED = 12
        private const val KIND_E2E_UNDECRYPTABLE = 13
        private const val KIND_E2E_STATE_CHANGED = 14

        /** The C ABI this SDK is written for. */
        private const val ABI_VERSION = 2

        /**
         * Starts a phone on the Core; throws [PhoneException] when the Core refuses. [toneHz] non-zero:
         * the phone's microphone is that tone; [bridge]: a [BridgeCore.handle] to join, or 0. [messageTypes]: the
         * Content-Types of the messages the phone accepts; null or empty is "text/plain". [endToEnd]: the phone's
         * end-to-end text, null for none. [networks]: the networks of the device, for an account that follows them, which
         * does not start without ([PhoneError.InvalidArgument]).
         * [abiVersion], [nativeStop] and [stopOn] (where the native stop runs) are seams for tests.
         */
        @Suppress("LongParameterList")
        fun start(
            account: Account,
            playbackRate: Int,
            toneHz: Int = 0,
            bridge: Long = 0L,
            messageTypes: List<String>? = null,
            endToEnd: EndToEnd? = null,
            networks: NetworkSource? = null,
            abiVersion: () -> Int = Native::abiVersion,
            nativeStop: (Long) -> Int = Native::phoneStop,
            stopOn: CoroutineDispatcher = OwnThread,
        ): NativeCoreBridge {
            if (abiVersion() != ABI_VERSION) throw PhoneException(PhoneError.AbiMismatch)
            if (account.followsNetworkChanges && networks == null) throw PhoneException(PhoneError.InvalidArgument)
            val core = NativeCoreBridge(nativeStop, stopOn, endToEnd?.save)
            try {
                val encryption = account.encryptionCodes
                val servers = IceArrays(account.iceServers)
                val phone = Native.phoneStart(
                    account.user, account.password, account.domain, account.port,
                    account.transport.code, playbackRate, account.outboundProxy, toneHz, bridge, messageTypes?.joinToString(","),
                    account.caFile, endToEnd?.key, endToEnd?.state, encryption.mediaEncryption, encryption.keyExchange,
                    account.ice.code, servers.kinds, servers.hosts, servers.ports, servers.users, servers.passwords,
                    if (account.followsNetworkChanges) 1 else 0, core.listener,
                )
                core.handle.open(phone)
            } catch (e: NativeException) {
                throw PhoneException(PhoneError.ofStatus(e.status))
            }
            if (account.followsNetworkChanges && networks != null) {
                try {
                    core.follower = NetworkFollower(networks, core::networkChanged)
                } catch (e: Throwable) { // an app that took the permission out of the manifest, or has too many callbacks
                    core.requestStop()
                    throw e
                }
            }
            return core
        }

        private fun registrationOf(state: Int, status: Int, expires: Int, reason: String): Registration =
            when (state) {
                2 -> Registration.Registered(expires)
                3 -> Registration.Failed(status.takeIf { it > 0 }, reason)
                4 -> Registration.Lost(reason)
                5 -> Registration.Stopped
                else -> Registration.Registering
            }

        private fun statsOf(v: LongArray) = CallStats(
            hasVideo = v[0] != 0L, durationMs = v[1], audioRtpSent = v[2], audioRtpReceived = v[3],
            audioRtpLost = v[4], videoRtpSent = v[5], videoRtpReceived = v[6], videoFramesEncoded = v[7],
            videoFramesDecoded = v[8], videoKeyframesSent = v[9], videoPliSent = v[10],
            videoPliReceived = v[11], videoBytesSent = v[12],
        )
    }
}
