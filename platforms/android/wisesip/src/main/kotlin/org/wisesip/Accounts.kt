package org.wisesip

import android.content.Context
import android.content.pm.PackageManager
import java.util.concurrent.RejectedExecutionException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalForInheritanceCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.completeWith
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.FlowCollector
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.emitAll
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.transformWhile
import kotlinx.coroutines.launch
import org.wisesip.internal.BridgeCore
import org.wisesip.internal.CoreBridge
import org.wisesip.internal.NativeBridgeCore
import org.wisesip.internal.NativeCoreBridge
import org.wisesip.internal.NetworkSource
import org.wisesip.internal.SystemNetworks
import org.wisesip.media.AudioIo
import org.wisesip.media.BridgeMedia
import org.wisesip.media.AudioDriver
import org.wisesip.media.CameraCapture
import org.wisesip.media.CallKeepAlive
import org.wisesip.media.CallKeeper
import org.wisesip.media.CameraDriver
import org.wisesip.media.PictureSink
import org.wisesip.media.awaitDevices
import org.wisesip.media.deviceScope
import org.wisesip.media.runner

/** What [Accounts] reports, each tagged with the account it happened on (call ids are only unique per account). */
sealed interface AccountEvent {
    val account: Account

    data class RegistrationChanged(override val account: Account, val registration: Registration) : AccountEvent

    /** A call started ringing on [account]. */
    data class Incoming(override val account: Account, val call: Call) : AccountEvent

    /** Any other change of a call's state. */
    data class CallChanged(override val account: Account, val call: Call) : AccountEvent {
        /** Whether the call showed Ended when this event was decided (not when it is collected); set once, under the lock. */
        @Volatile
        internal var endedWhenDecided: Boolean = false
    }

    /** The Bridge routes the audio of [call] differently now. */
    data class ModeChanged(override val account: Account, val call: Call, val mode: Accounts.Mode) : AccountEvent

    /**
     * A message event of [account]'s phone, [MessageEvent.StateSaveFailed] included: the [Phone.messages] of a phone
     * that an [Accounts] owns yields nothing, its message events come here.
     */
    data class Message(override val account: Account, val event: MessageEvent) : AccountEvent
}

/**
 * Several accounts at once: one [Phone] each, joined by one audio Bridge that mixes them. Call
 * waiting, focus, merge and split are commands here; the Bridge answers with [Mode]s.
 *
 * The phones of an [Accounts] take their audio from the Bridge. With a [Context] and not
 * [MediaOptions.Custom], one device audio (the microphone and the speaker, 48000 Hz) runs while any call
 * of any account is active and joins the Bridge; the app can also feed it with [pushAudio] and read
 * [onAudio]. Pictures: with a [Context] and [MediaOptions.Automatic], one camera runs while an active call of
 * a phone whose camera is enabled has video, and feeds every active call with video of every account (the app
 * asks for the permission; the front camera, or the one there is: [Phone.cameraFacing] does nothing here);
 * with [MediaOptions.Synthetic] each of those calls sends the synthetic pictures; with [MediaOptions.Custom]
 * the app pushes them ([Phone.pushVideo]). Stop it with [stop] or [close]; the phones stop first, then the Bridge. Once a stop has
 * begun, [add], [startCall], [dial], [merge], [split], [focus], [hold] and [pushAudio] throw
 * [PhoneException] with [PhoneError.Stopped].
 */
class Accounts internal constructor(
    private val media: MediaOptions,
    @Suppress("unused") private val context: Context?,
    private val bridge: BridgeCore,
    private val startPhone: (Account, Long) -> CoreBridge,
    private val dispatcher: CoroutineDispatcher,
    /** The device audio, given what to do with each microphone piece; null: none. */
    audio: ((onMicrophone: (ShortArray) -> Unit) -> AudioDriver?) = { null },
    hasPermission: (String) -> Boolean = { false },
    /** The one camera, given what to do with each picture; null: none. */
    camera: (onPicture: PictureSink) -> CameraDriver? = { null },
    /** What keeps the process in the foreground during calls; null: nothing. */
    keeper: CallKeeper? = null,
    /** Starts a phone with the message types and the end-to-end of its [add]; by default [startPhone], which takes neither. */
    private val startPhoneWith: (Account, Long, List<String>, EndToEnd?) -> CoreBridge =
        { account, handle, _, _ -> startPhone(account, handle) },
) : AutoCloseable {
    /** What the Bridge does with the audio of a call. */
    enum class Mode { Idle, Held, Private, Merged }

    /**
     * Starts the Bridge. [microphoneToneHz] non-zero: the Bridge's microphone is that tone (a test input).
     * Throws [PhoneException] when the Core refuses.
     */
    constructor(
        media: MediaOptions = MediaOptions.Automatic,
        context: Context? = null,
        microphoneToneHz: Int = 0,
    ) : this(media, context, microphoneToneHz, context?.let(::SystemNetworks))

    /** Its phones watch [networks]; null: an account that follows the device's networks is refused. */
    internal constructor(media: MediaOptions, context: Context?, microphoneToneHz: Int, networks: NetworkSource?) : this(
        media, context, NativeBridgeCore.start(PLAYBACK_RATE, microphoneToneHz),
        { account, handle -> NativeCoreBridge.start(account, PLAYBACK_RATE, bridge = handle, networks = networks) },
        Dispatchers.Default,
        { onMicrophone -> if (media == MediaOptions.Custom) null else context?.let { AudioIo(it, onMicrophone) } },
        { permission -> context?.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED },
        { onPicture -> if (media == MediaOptions.Automatic) context?.let { CameraCapture(it, onPicture) } else null },
        context?.let { CallKeepAlive(it) },
        startPhoneWith = { account, handle, messageTypes, endToEnd ->
            NativeCoreBridge.start(
                account, PLAYBACK_RATE, bridge = handle, messageTypes = messageTypes, endToEnd = endToEnd,
                networks = networks,
            )
        },
    )

    /**
     * Holds the events of a phone back until the phone is listed: its first event comes after [list] and [phones] show
     * it. Under [lock]; opened once, by [add].
     */
    private class Gate {
        var open = false
        var dropped = false
        val held = ArrayList<() -> Unit>()
    }

    private class Entry(val account: Account, key: Long, val phone: Phone, val gate: Gate) {
        /** What the Bridge's modes name the phone by, under [lock]; 0 once another phone has it. Never for a native call. */
        var key = key

        /** The call the Bridge's mode for the phone applies to now: the phone's active call; null when it has none. */
        var modeCall: Call? = null
    }

    /** An [add] in flight: its phone is starting and is not in [entries] yet. [done] completes when it is over. */
    private class Starting(val account: Account) {
        val done = CompletableDeferred<Unit>()
    }

    /**
     * A phone that is in no list any more and has to stop: removed, found by [Accounts.stop], or rejected by [add].
     * [stopPhone] returns once the phone has really stopped, and can be called again after it has failed.
     */
    private class Leaving(val account: Account, val key: Long, val stopPhone: suspend () -> Unit) {
        /** Under [lock]: the newest try. It completes when the phone has stopped, or with why that failed. */
        var attempt: CompletableDeferred<Unit>? = null
    }

    private val lock = Any()

    /** Names this [Accounts] in its calls ([Call.home]) and keeps nothing alive. */
    private val home = Any()
    private val entries = ArrayList<Entry>()

    /** The adds in flight, under [lock]: [stop] waits for them, since each may have started a phone on the Bridge. */
    private val starting = ArrayList<Starting>()

    /**
     * The newest mode the Bridge told for each leg, also before the phone is known here or has a call. It is
     * dropped when the phone is removed or the call it was applied to ends.
     */
    private val modes = HashMap<Long, Mode>()

    /** The listing: written with no lock held, only forwards (see [ListCell]). */
    private val listing = ListCell()

    /** Under [lock]: the number of the newest listing decided. */
    private var listingVersion = 0L

    /**
     * The phones whose calls the devices follow: those of [entries], so none once a stop has begun. Written under [lock]
     * with them, and read without it.
     */
    @Volatile
    private var running: List<Phone> = emptyList()

    /** Sent to by the drainer only. */
    private val stream = EventStream()

    /** Has no parent and is never cancelled: the stops and removals run here, so no caller's cancellation reaches them. */
    private val scope = CoroutineScope(SupervisorJob() + dispatcher)

    /**
     * The phones that still have to stop, under [lock]: each stays until it has, whoever waits for it. [stop] stops them
     * all before the Bridge, which refuses while a phone names it; one whose stop failed is tried again.
     */
    private val leaving = ArrayList<Leaving>()

    /** The gates of listed phones that are not open yet, under [lock]. */
    private val closedGates = ArrayList<Gate>()

    /** The keys of the phones in [leaving], under [lock]: a mode the Core still sends for one is not kept. */
    private val gone = HashSet<Long>()

    /**
     * What is to happen outside the lock, in the order it was decided under it (a flow write, an event), under [lock].
     * One drainer at a time runs it, so app code in a collector never runs under a lock and cannot reorder it.
     */
    private val outbox = java.util.ArrayDeque<() -> Unit>()
    private var draining = false

    /** Set, under [lock], by the first [stop], and by each one that tries again: the result of the newest try. */
    @Volatile // [pushAudio] reads it without the lock
    private var stopping: CompletableDeferred<Unit>? = null

    /** Under [lock]: the Bridge has stopped, so there is nothing to try again. */
    private var bridgeStopped = false

    /**
     * The accounts that have a phone here, in the order they were added: not one whose removal has begun, and none from
     * the beginning of a [stop] on, also when the Bridge refuses to stop. A collector that runs on the thread that
     * writes the list (`Dispatchers.Unconfined`) must not wait for [stop], which waits for it: collect on another
     * dispatcher, or launch the stop. The same holds for [phones].
     */
    val list: StateFlow<List<Account>> get() = listing.accounts

    /** The phones, in the order of [list]; what is said there of a collector holds here too. */
    val phones: StateFlow<List<Phone>> get() = listing.phones

    /**
     * Everything that happens on any account, none dropped, in the order it was decided; a collector that comes
     * late misses earlier events. They are sent by one thread at a time, never one of the Core's, with no SDK lock held: an event already
     * decided can arrive after [remove] or [stop] has returned, and a collector that blocks delays the events
     * (and the [Call.mode] updates) of every account. The flow completes once a [stop] has stopped the Bridge and
     * everything decided before has been collected, which can be after that [stop] has returned; it stays open when
     * the Bridge refuses to stop; a collector that comes after that completes at once, and
     * `first()` then throws [NoSuchElementException]. This is a [Flow], since a `SharedFlow` cannot end: it has no
     * `replayCache`, `subscriptionCount` or `onSubscription`. To miss nothing, start the collector undispatched
     * before the first [add].
     */
    val events: Flow<AccountEvent> get() = stream.events

    /**
     * The Bridge's speaker: 20 ms of mono audio at 48000 Hz, on a thread of the Core. It may use [pushAudio],
     * [Phone.isMuted], [Phone.isCameraEnabled] and [Phone.pushVideo], and the commands of a [Call]. It must not call [add], [merge], [split],
     * [focus] or [hold], nor make a [Phone] or an [Accounts]: the Core takes none of these inside a callback. It must
     * not call [startCall] or [dial], which can wait for a lock that a collector holds.
     * Nor may it wait, itself or through another thread, for a [stop], a [remove],
     * [Call.stats], a change of a call ([dial]) or any other callback, of whichever phone; nor take a lock that some
     * thread holds across a stop or [Call.stats], or while it waits for a callback. Hand such work to another
     * thread and return.
     */
    @Volatile
    var onAudio: ((samples: ShortArray, sampleRate: Int) -> Unit)? = null

    private val deviceAudio = BridgeMedia(
        media,
        audio { piece -> pushMicrophone(piece) },
        camera { got, format, width, height, rotation, planes, strides ->
            pushPicture(got) { it.pushVideo(format, width, height, rotation, planes, strides) }
        },
        deviceScope(dispatcher).runner(),
        keeper,
        hasPermission,
    )

    /**
     * On the camera's thread: [push] for each phone with an active call with video and its camera on, all that since
     * before the SDK [got] the picture. No lock is taken, as commands can hold all of them for long, and nothing waits
     * for a push. Each phone is checked just before its own push, as the pushes before it can take long: so of what ends
     * or begins the pictures of a phone (a removal, a stop, the end of a call, the camera's switch), only the one
     * push whose check came before that can still follow it. A push waits for no callback.
     */
    private fun pushPicture(got: Long, push: (Phone) -> Unit) {
        for (phone in running) {
            try {
                if (phone.takesPicture(got) && running.any { it === phone }) push(phone)
            } catch (_: PhoneException) {
                // This phone is stopping, or the Core refused one picture: the others still get it.
            }
        }
    }

    private fun pushMicrophone(piece: ShortArray) {
        try {
            pushAudio(piece, PLAYBACK_RATE, 1)
        } catch (_: PhoneException) {
            // The Bridge is stopping: the piece is dropped.
        }
    }

    /**
     * The devices follow the calls: audio runs while any account has an active call, the camera while one of them
     * has video and its phone's camera is enabled. A call counts until it, its phone or the accounts begin to end, as
     * far as that is known here, and not until it has ended. Both are read when a device follows them, so the last time
     * always sees the newest calls. Waits for no device; see [BridgeMedia.refresh] for what it returns.
     */
    private fun refreshMedia() = deviceAudio.refresh(
        video = { running.any { it.wantsCamera } },
    ) {
        running.count { it.wantsAudio }
    }

    init {
        bridge.onAudio = { samples, rate ->
            deviceAudio.play(samples, rate)
            onAudio?.invoke(samples, rate)
        }
        bridge.onMode = ::onBridgeMode
    }

    /**
     * Starts a phone for [account] and registers it in the background ([AccountEvent.RegistrationChanged]
     * says how that goes). Throws [PhoneException]: [PhoneError.InvalidArgument] for an account (user and
     * domain) that is here already, [PhoneError.Stopped] when a stop begins before the phone is listed, or what the
     * Core says. It does not suspend: when the coroutine that calls it is cancelled meanwhile, the phone is still
     * added, and is in [phones]. [messageTypes] and [endToEnd] are as for the [Phone] constructor; without [endToEnd]
     * the text [sendMessage] throws [PhoneError.WrongState]. The phone's message events come as [AccountEvent.Message]
     * of [events]; its own [Phone.messages] yields nothing.
     */
    fun add(account: Account, messageTypes: List<String> = listOf("text/plain"), endToEnd: EndToEnd? = null): Phone {
        val start = Starting(account)
        synchronized(lock) {
            if (stopping != null) throw PhoneException(PhoneError.Stopped)
            if (entries.any { sameAccount(it.account, account) } || starting.any { sameAccount(it.account, account) }) {
                throw PhoneException(PhoneError.InvalidArgument)
            }
            starting += start
        }
        val core = try {
            bridge.withHandle { startPhoneWith(account, it, messageTypes, endToEnd) }
        } catch (e: Throwable) {
            synchronized(lock) { starting -= start }
            start.done.complete(Unit)
            throw e
        }
        val key = core.phoneKey
        try {
            // Synthetic: the phone's calls send the Core's pictures; their audio is the Bridge's.
            if (media == MediaOptions.Synthetic) core.setInputs(AUDIO_FEED, SYNTHETIC_CAMERA)
        } catch (e: Throwable) {
            reject(start, Leaving(account, key, core::stop))
            throw e
        }
        val gate = Gate()
        val observer = object : PhoneObserver {
            override fun registration(registration: Registration) {
                sendLater { enqueueEvent(gate, AccountEvent.RegistrationChanged(account, registration)) }
            }

            override fun mode(mode: Int) = onPhoneMode(gate, mode)

            override fun call(call: Call, created: Boolean) = onCall(account, gate, call, created)

            override fun callEnding(call: Call) = onCallEnding(account, gate, call)

            override fun requested(phone: Phone, audio: Boolean, camera: Boolean) {
                // A phone that is leaving asks for nothing, also while another one keeps the devices wanted. Without
                // [lock], which a routing command can hold for long.
                if (running.any { it === phone }) deviceAudio.request(audio, camera)
            }

            override fun cameraEnabledChanged() {
                refreshMedia()
            }

            override val camera: CameraDriver? get() = deviceAudio.camera

            override fun ending() {
                refreshMedia()
            }

            override fun message(event: MessageEvent) {
                sendLater { enqueueEvent(gate, AccountEvent.Message(account, event)) }
            }
        }
        val phone = Phone(MediaOptions.Custom, null, core, dispatcher, account, observer, home, hasEndToEnd = endToEnd != null)
        var listed: ListCell.Snapshot? = null
        synchronized(lock) {
            if (stopping != null) {
                gate.dropped = true
            } else {
                starting -= start
                // A phone here that the app stopped itself had the key before: it names the new phone now.
                for (old in entries) if (old.key == key) old.key = 0L
                val entry = Entry(account, key, phone, gate)
                entries += entry
                closedGates += gate
                // The Core gave this phone the key, so no phone has it any more: one still being removed is already
                // freed. The key and the entry change in one step, so that removal's cleanup sees one or the other.
                gone -= key
                reapply(entry, announce = false)
                listed = snapshotListing()
            }
        }
        val listing = listed
        if (listing == null) {
            // A stop began while the phone started: that stop waits for this one.
            reject(start, Leaving(account, key, phone::stop))
            throw PhoneException(PhoneError.Stopped)
        }
        start.done.complete(Unit)
        // Listed first, then the phone's events: with no lock held, so a collector of the lists may run app code.
        this.listing.publish(listing)
        send { open(gate) }
        return phone
    }

    /** The phone that [start] started is not added: it becomes [phone], which a stop waits for, before the add is over. */
    private fun reject(start: Starting, phone: Leaving) {
        synchronized(lock) {
            leave(phone)
            starting -= start
        }
        // Begun before the add is over, so that the stop that waits for it joins this try and reports its failure.
        stopLeaving(phone)
        start.done.complete(Unit)
    }

    /** Under [lock]. */
    private fun leave(phone: Leaving) {
        // A phone here that the app stopped itself had the key before.
        for (old in entries) if (old.key == phone.key) old.key = 0L
        leaving += phone
        gone += phone.key
        modes -= phone.key
    }

    /**
     * Stops [phone] in [scope], or joins the try that runs. The phone has left only once it has really stopped, and
     * only then is its key free.
     */
    private fun stopLeaving(phone: Leaving): Deferred<Unit> {
        val mine = CompletableDeferred<Unit>()
        synchronized(lock) {
            phone.attempt?.takeIf { !it.isCompleted || phone !in leaving }?.let { return it }
            phone.attempt = mine
        }
        work(mine) {
            phone.stopPhone()
            synchronized(lock) {
                leaving -= phone
                // A new phone may have the key already (the Core frees the pointer before the stop returns): then
                // the key and its modes are the new phone's.
                if (entries.none { it.key == phone.key } && leaving.none { it.key == phone.key }) {
                    gone -= phone.key
                    modes -= phone.key
                }
            }
        }
        return mine
    }

    /**
     * Runs [body] in [scope], where no caller can cancel it, then completes [result] with what it gave. When the scope
     * takes no more work before [body] begins, that is the failure: its dispatcher cancels the job, or throws
     * ([Dispatchers.Default] does after `Dispatchers.shutdown()`). A shutdown while [body] runs is not covered: the
     * callers can then wait for ever. Async, which keeps that exception, where launch would also give it to the
     * thread's uncaught exception handler.
     */
    private fun work(result: CompletableDeferred<Unit>, body: suspend () -> Unit) {
        val failed = { cause: Throwable? -> result.completeExceptionally(IllegalStateException("the SDK could not run a stop", cause)) }
        try {
            scope.async { result.completeWith(attempt(body)) }.invokeOnCompletion { failed(it) }
        } catch (e: RejectedExecutionException) {
            failed(e)
        }
    }

    /** What [body] gives; a cancellation is a failure like any other, since a caller would take it for its own. */
    private suspend fun attempt(body: suspend () -> Unit): Result<Unit> = try {
        Result.success(body())
    } catch (e: CancellationException) {
        Result.failure(IllegalStateException("a stop was cancelled", e))
    } catch (e: Throwable) {
        Result.failure(e)
    }

    /**
     * Stops the phone of [account] (and ends its calls) and suspends until it has stopped; the others go on. The
     * account leaves [list], and the devices close if no other call needs them, as this begins; it waits for them, but
     * for no more than a second once the phone has stopped. No picture of the shared camera is handed to the Core for
     * the phone from then on, except one that was already being handed over: it waits for no push. Does nothing for an
     * unknown account. A second call while the phone stops waits for that stop too and gives its result; after a
     * failure, the next call tries again ([IllegalStateException]: there was no thread for the phone's stop, so it still
     * runs). Cancelling the caller ends only its wait. Events already decided for the phone can still arrive
     * after this returns (see [events]).
     */
    suspend fun remove(account: Account) {
        var listed: ListCell.Snapshot? = null
        val phones = synchronized(lock) {
            val entry = entries.firstOrNull { sameAccount(it.account, account) }
            if (entry == null) {
                leaving.filter { sameAccount(it.account, account) }
            } else {
                entries -= entry
                entry.modeCall = null
                val phone = Leaving(entry.account, entry.key, entry.phone::stop)
                leave(phone)
                listed = snapshotListing()
                listOf(phone)
            }
        }
        // Started before anything that can run app code or be cancelled. The devices close now if no other call needs
        // them, beside the phone's stop and not after it, so neither waits for the other.
        val devices = listed?.let { refreshMedia() }
        val stops = phones.map { stopLeaving(it) }
        listed?.let { listing.publish(it) }
        stops.forEach { it.await() }
        devices?.let { awaitDevices(it) }
    }

    /**
     * Dials [to] from [from]; throws [PhoneException] ([PhoneError.InvalidArgument] for an account not added). Not for
     * a callback of the Core, as [Phone.startCall] says.
     */
    fun startCall(from: Account, to: String, video: Boolean = true): Call {
        val entry = synchronized(lock) {
            if (stopping != null) throw PhoneException(PhoneError.Stopped)
            entryOf(from)
        }
        return entry.phone.startCall(to, video).also { sendLater { reapply(entry, announce = true) } }
    }

    /**
     * Sends an end-to-end encrypted [text] from [from] to [to] and returns when the PBX has taken it; the far end's
     * [MessageEvent.Delivered] comes as an [AccountEvent.Message] of [from], and can come before this returns. As
     * [Phone.sendMessage], which see for the errors, plus [PhoneError.InvalidArgument] for an account that is not here
     * (also one removed) and [PhoneError.Stopped] once a [stop] has begun; [PhoneError.WrongState] for an account added
     * without [EndToEnd]. Nothing is logged of the text.
     */
    suspend fun sendMessage(from: Account, to: String, text: String): MessageReceipt = phoneOf(from).sendMessage(to, text)

    /**
     * Sends a message (a SIP MESSAGE, not encrypted) of [body] from [from] to [to] and returns when the far end has
     * taken it. As [Phone.sendMessage], plus [PhoneError.InvalidArgument] for an account that is not here (also one
     * removed) and [PhoneError.Stopped] once a [stop] has begun. Works during a call; nothing is logged of the body.
     */
    suspend fun sendMessage(from: Account, to: String, contentType: String, body: ByteArray): MessageReceipt =
        phoneOf(from).sendMessage(to, contentType, body)

    /** The phone of [account]: [PhoneError.Stopped] once a stop has begun, [PhoneError.InvalidArgument] for one not here. */
    private fun phoneOf(account: Account): Phone = synchronized(lock) {
        if (stopping != null) throw PhoneException(PhoneError.Stopped)
        entryOf(account).phone
    }

    /** [startCall], then [Call.awaitConnected]. */
    suspend fun dial(from: Account, to: String, video: Boolean = true): Call =
        startCall(from, to, video).also { it.awaitConnected() }

    /**
     * Mixes the audio of these calls (two or more, on different accounts) in one conversation. Like [split], [focus]
     * and [hold], it throws [PhoneException] and changes nothing: [PhoneError.NoSuchCall] when a call has ended or is
     * not its phone's current call (so it does not prove that the call has ended) or its phone was removed, [PhoneError.Stopped] when the app has stopped a call's
     * phone itself, [PhoneError.InvalidArgument] for a call that was never one of these accounts'.
     */
    fun merge(calls: List<Call>) = routed(calls) { keys -> bridge.merge(keys, calls.map { it.id }) }

    /** Takes [call] out of a merged group and makes it the private one; the rest of the group is held. */
    fun split(call: Call) = routed(listOf(call)) { bridge.split(it.single(), call.id) }

    /** Makes [call] the one the microphone and speaker follow; the others are held. */
    fun focus(call: Call) = routed(listOf(call)) { bridge.focus(it.single(), call.id) }

    /** Puts [call] on hold; for one that is held already it tries SIP again when the last attempt failed. */
    fun hold(call: Call) = routed(listOf(call), opens = false) { bridge.hold(it.single(), call.id) }

    /** The Bridge's microphone: 16-bit mono or interleaved stereo, any of the Core's rates. */
    fun pushAudio(samples: ShortArray, sampleRate: Int, channels: Int) {
        if (stopping != null) throw PhoneException(PhoneError.Stopped)
        bridge.pushAudio(samples, samples.size / channels.coerceAtLeast(1), sampleRate, channels)
    }

    /**
     * Stops every phone, all at once and even when one fails, then the Bridge, and suspends until all are done; it
     * waits for an [add] in flight too. Throws the first failure, in the order of the accounts ([IllegalStateException]
     * when there was no thread for the stop of a phone, which still runs then; [PhoneException] when it is the Bridge that refuses; the Bridge
     * and its callbacks then stay alive, [events] stays open, and the next call tries again). A call during a stop,
     * or after the Bridge has stopped, gives that stop's result. Cancelling the caller ends only its wait: the stop
     * goes on. [list] and [phones] are empty when [close], or the beginning of this, has returned to its caller's
     * thread, and stay so when the Bridge refuses. The devices close first; the phones are asked after that, or after a
     * second when a device has not closed. A device that fails to close, or does not in time, is logged and is never
     * the result of a stop or a [remove]. It waits for no push. Once the stop has begun, except for one that was being handed over, no picture of the shared camera is
     * handed to the Core any more, and [pushAudio] is refused, also for the devices' microphone; a piece of sound that
     * was being handed over as the stop began can still go.
     *
     * The end of [events] is decided before this returns, after everything else; but it, and events before it, can
     * still be on their way to the collectors then. To wait for it, wait for the collector to complete, and not in a
     * collector. This does not wait for it itself: a collector that waits for a stop would wait for its own end, and
     * one that blocks would keep every stop waiting.
     */
    suspend fun stop() = beginStop().await()

    /** Begins a stop without waiting: [add] and the commands are refused when this returns. */
    override fun close() {
        beginStop()
    }

    /** Begins a stop, or tries a failed one again, or gives the one that runs or has stopped the Bridge. */
    private fun beginStop(): Deferred<Unit> {
        val mine = CompletableDeferred<Unit>()
        val begun = synchronized(lock) {
            stopping?.takeIf { bridgeStopped || !it.isCompleted }?.let { return it }
            stopping = mine
            entries.forEach { leave(Leaving(it.account, it.key, it.phone::stop)) }
            entries.clear()
            modes.clear()
            val tries = leaving.associateWith { phone -> phone.attempt?.takeIf { !it.isCompleted } }
            Begun(snapshotListing(), tries, starting.toList())
        }
        work(mine) { stopAll(begun) }
        // Here, so that the lists are empty when this returns; a collector that blocks in it holds up no device or phone.
        listing.publish(begun.listed)
        // The end of the events after the result: a collector that stops again when they end does not wait for itself.
        mine.invokeOnCompletion { if (synchronized(lock) { bridgeStopped }) scope.launch { drain() } }
        return mine
    }

    /**
     * What a stop found as it began: the empty lists, the adds in flight, and the phones to stop, each with the try
     * that ran then: its failure is this stop's, also when it comes while the devices close. One that had failed
     * before is tried again.
     */
    private class Begun(
        val listed: ListCell.Snapshot,
        val leaving: Map<Leaving, Deferred<Unit>?>,
        val adds: List<Starting>,
    )

    private suspend fun stopAll(begun: Begun) {
        var failure: Throwable? = null
        suspend fun step(body: suspend () -> Unit) {
            val failed = attempt(body).exceptionOrNull()
            failure = failure ?: failed
        }
        // The devices first, but a device that does not close in time keeps no phone running. Their pictures and sound
        // are refused from the beginning of the stop on (but for a piece of sound on its way), so this wait sends no more.
        awaitDevices(refreshMedia())
        // All at once: a phone that is stuck keeps no other running.
        val stops = LinkedHashMap<Leaving, Deferred<Unit>>()
        for ((phone, running) in begun.leaving) stops[phone] = running ?: stopLeaving(phone)
        // The caller that began the stop writes it too; whoever is second finds it written. So the lists are empty when
        // any caller gets the result.
        listing.publish(begun.listed)
        // No add begins any more. One that is over has either been listed before the stop began, or its phone is leaving.
        begun.adds.forEach { it.done.await() }
        // A phone rejected meanwhile is being stopped: a try that has failed already is this stop's failure, not retried.
        synchronized(lock) { leaving.toList() }.forEach { phone ->
            stops.getOrPut(phone) { synchronized(lock) { phone.attempt } ?: stopLeaving(phone) }
        }
        for (stop in stops.values) step { stop.await() }
        step {
            bridge.stop()
            synchronized(lock) {
                bridgeStopped = true
                // A phone still being added: its listing is older than the empty one, so nothing is left to wait for.
                closedGates.toList().forEach { open(it) }
                enqueue { stream.end() }
            }
        }
        failure?.let { throw it }
    }

    /**
     * A Bridge command for the phones of [calls]. [lock] makes it one step against [remove] and the calls' ends;
     * [Phone.withKey] makes it one step against a stop of a phone, which the app can ask for at any time. Every call
     * is checked before the command runs, and the error does not depend on where a call stands: first a call that was
     * never one of these accounts', then a stopped phone, then a removed phone or a call that is not current. The end of a call can still be on its way here: the command names each call,
     * and the Core checks it again in one step with the change. [opens]: it can let these calls' far
     * ends see what they did not ([Phone.beforePictures]). The Core sees to the sound (R18). It waits for no push, and
     * no push waits for [lock].
     */
    private fun routed(calls: List<Call>, opens: Boolean = true, command: (List<Long>) -> Unit) = synchronized(lock) {
        if (stopping != null) throw PhoneException(PhoneError.Stopped)
        if (calls.any { it.home !== home }) throw PhoneException(PhoneError.InvalidArgument)
        // None for a call of a phone that was removed; never another phone for its account.
        val phones = calls.map { call -> entries.firstOrNull { it.phone.owns(call) }?.phone }
        withKeys(phones.filterNotNull(), emptyList()) { keys ->
            for ((call, phone) in calls.zip(phones)) {
                if (phone?.isCurrent(call) != true) throw PhoneException(PhoneError.NoSuchCall)
            }
            if (opens) phones.forEach { it?.beforePictures() }
            command(keys)
        }
    }

    /** Runs [command] with the keys of all [phones] taken, one inside the other. */
    private fun withKeys(phones: List<Phone>, keys: List<Long>, command: (List<Long>) -> Unit) {
        val next = phones.getOrNull(keys.size) ?: return command(keys)
        next.withKey { withKeys(phones, keys + it, command) }
    }

    private fun sameAccount(x: Account, y: Account) = x.user == y.user && x.domain == y.domain

    private fun entryOf(account: Account): Entry = synchronized(lock) {
        entries.firstOrNull { sameAccount(it.account, account) }
    } ?: throw PhoneException(PhoneError.InvalidArgument)

    /** Under [lock], after each change of [entries]: what is to be listed; the devices follow it at once. */
    private fun snapshotListing(): ListCell.Snapshot {
        running = entries.map { it.phone }
        return ListCell.Snapshot(++listingVersion, entries.map { it.account }, running)
    }

    /** Under [lock]: the phone has been listed, so its events may go out, those held back first. */
    private fun open(gate: Gate) {
        gate.open = true
        outbox.addAll(gate.held)
        gate.held.clear()
        closedGates -= gate
    }

    /** Under [lock]: queues [event] for sending; held back while its phone is not listed yet. */
    private fun enqueueEvent(gate: Gate, event: AccountEvent) {
        val action = { stream.send(event) }
        when {
            gate.open -> enqueue(action)
            !gate.dropped -> gate.held += action
        }
    }

    /**
     * Under [lock]: the Bridge's mode of the phone applies to its [Phone.modeCall] and to no other; every other
     * call of it is idle. A call that ended takes the mode with it. Returns the active call.
     */
    private fun reapply(entry: Entry, announce: Boolean): Applied {
        val held = entry.modeCall
        if (held != null && held.state.value is CallState.Ended) {
            modes -= entry.key
            entry.modeCall = null
            decide(held, Mode.Idle)
        }
        val active = entry.phone.modeCall
        val mode = modes[entry.key] ?: Mode.Idle
        var changed = false
        for (call in entry.phone.calls.value) {
            val did = decide(call, if (call === active) mode else Mode.Idle)
            if (call === active) changed = did
        }
        entry.modeCall = active
        // A mode that was kept for a phone without an active call, and a call has become active: tell the app.
        if (announce && changed && active != null) enqueueEvent(entry.gate, AccountEvent.ModeChanged(entry.account, active, mode))
        return Applied(active, mode, changed)
    }

    /** What [reapply] found: the phone's active call, its mode now, and whether that call's mode just changed. */
    private class Applied(val call: Call?, val mode: Mode, val changed: Boolean)

    /** Under [lock]: decides [call]'s mode and queues showing it; false when it is the same or the call is ending. */
    private fun decide(call: Call, mode: Mode): Boolean {
        if (call.isEnding || call.decidedMode == mode) return false
        call.decidedMode = mode
        enqueue { call.publishMode(mode) }
        return true
    }

    /** Under [lock]. */
    private fun enqueue(action: () -> Unit) {
        outbox.add(action)
    }

    /** For tests: queues [action] and drains, as every decision does. */
    internal fun post(action: () -> Unit) = send { enqueue(action) }

    /** For tests: whether this thread holds the lock that guards the decisions. */
    internal fun holdsLock(): Boolean = Thread.holdsLock(lock)

    /** Decides under [lock], then runs what was queued, with no lock held. */
    private inline fun send(decide: () -> Unit) {
        try {
            synchronized(lock) { decide() }
        } finally {
            drain()
        }
    }

    /**
     * [send] for a phone's event thread, and for [startCall]: the collectors run on a coroutine of their own, so one
     * that waits for a phone's stop does not block the thread the stop waits for, nor the caller.
     */
    private inline fun sendLater(decide: () -> Unit) {
        try {
            synchronized(lock) { decide() }
        } finally {
            scope.launch { drain() }
        }
    }

    /** Runs the queue in order, outside every lock; a drainer already running takes what this thread queued. */
    private fun drain() {
        synchronized(lock) {
            if (draining) return
            draining = true
        }
        // An error in one action does not strand the rest: the drainer goes on, then reports the first error.
        var failure: Throwable? = null
        while (true) {
            val next = synchronized(lock) { outbox.poll() ?: run { draining = false; null } } ?: break
            try {
                next()
            } catch (t: Throwable) {
                val first = failure
                if (first == null) failure = t else first.addSuppressed(t)
            }
        }
        failure?.let { throw it }
    }

    /**
     * The call is about to show its ended state: if its mode was not idle, the app is told it is (before the ended
     * event), the mode flow is idle before Ended can be seen, and nothing about the call follows.
     */
    private fun onCallEnding(account: Account, gate: Gate, call: Call) {
        call.isDoneWithDevices = true
        sendLater {
            entries.firstOrNull { it.gate === gate }?.let {
                if (it.modeCall === call) {
                    modes -= it.key
                    it.modeCall = null
                }
            }
            if (call.beginEnding()) enqueueEvent(gate, AccountEvent.ModeChanged(account, call, Mode.Idle))
        }
        call.finishEnding()
    }

    private fun onCall(account: Account, gate: Gate, call: Call, created: Boolean) {
        refreshMedia()
        sendLater {
            val applied = entries.firstOrNull { it.gate === gate }?.let { reapply(it, announce = false) }
            val event = if (created && call.state.value == CallState.Incoming) {
                AccountEvent.Incoming(account, call)
            } else {
                AccountEvent.CallChanged(account, call).also { it.endedWhenDecided = call.state.value is CallState.Ended }
            }
            enqueueEvent(gate, event)
            val active = applied?.call
            if (applied != null && applied.changed && active != null) {
                enqueueEvent(gate, AccountEvent.ModeChanged(account, active, applied.mode))
            }
        }
    }

    /**
     * On the Core's on_mode thread: only hands the mode over, and runs no app code. It goes behind the events the
     * Core told before it, so that it is not applied to a call whose end is still waiting. The mode of a phone that is
     * not known here yet is kept for [add].
     */
    private fun onBridgeMode(key: Long, raw: Int) {
        var stopped: Phone? = null
        while (true) {
            val phone = synchronized(lock) {
                if (key in gone) return
                val named = entries.firstOrNull { it.key == key && it.key != 0L }?.phone
                if (named == null || named === stopped) {
                    // A phone that has stopped takes no mode: its key is, or will be, another phone's.
                    modes[key] = modeOf(raw)
                    return
                }
                named
            }
            if (phone.postMode(raw)) return
            stopped = phone
        }
    }

    /**
     * On the phone's event thread, in the Core's order. An idle is always of a call that has been told as ended, and
     * that end has made the call idle; it can come when the next call is active, so it says nothing about a call.
     */
    private fun onPhoneMode(gate: Gate, raw: Int) {
        val mode = modeOf(raw)
        sendLater {
            val entry = entries.firstOrNull { it.gate === gate && it.key != 0L } ?: return@sendLater
            if (mode == Mode.Idle) {
                // A mode kept for a call that was never known here goes with it.
                if (entry.modeCall == null) modes -= entry.key
                return@sendLater
            }
            modes[entry.key] = mode
            val call = reapply(entry, announce = false).call ?: return@sendLater
            enqueueEvent(entry.gate, AccountEvent.ModeChanged(entry.account, call, mode))
        }
    }

    private fun modeOf(raw: Int): Mode = Mode.entries.getOrNull(raw) ?: Mode.Idle

    private companion object {
        /** The Bridge runs at 48000 Hz: the Kotlin device audio plays no other rate. */
        const val PLAYBACK_RATE = 48_000
        const val AUDIO_FEED = 0
        const val SYNTHETIC_CAMERA = 1
    }
}

/**
 * The events of an [Accounts]: none is dropped (the buffer grows with a slow collector), a collector that comes late
 * misses earlier ones, and [end] completes every collector, also one that comes after it. One sender at a time.
 */
private class EventStream {
    /** [event] null: the end. */
    private class Item(val number: Long, val event: AccountEvent?)

    // The newest item is replayed so that a late collector finds the end; any other item replayed is skipped by its number.
    private val items = MutableSharedFlow<Item>(replay = 1, extraBufferCapacity = Int.MAX_VALUE - 1)

    /** The number of the newest item, set before the item is sent. */
    @Volatile
    private var newest = 0L
    private var ended = false

    val events: Flow<AccountEvent> = flow {
        val before = newest
        emitAll(
            items.transformWhile { item ->
                if (item.event != null && item.number > before) emit(item.event)
                item.event != null
            },
        )
    }

    fun send(event: AccountEvent) = put(event)

    fun end() = put(null)

    private fun put(event: AccountEvent?) {
        if (ended) return
        ended = event == null
        val number = newest + 1
        newest = number
        items.tryEmit(Item(number, event))
    }
}

/**
 * The two lists of [Accounts], as one atomic state with a version: only a newer listing replaces an older one, so
 * the flows never go back, whichever thread writes last. Written with no lock held; a collector runs on the writer's
 * thread.
 */
internal class ListCell {
    /** One listing; [version] grows with every change decided under the lock. */
    class Snapshot internal constructor(val version: Long, val accounts: List<Account>, val phones: List<Phone>)

    private val state = MutableStateFlow(Snapshot(0, emptyList(), emptyList()))

    val accounts: StateFlow<List<Account>> = ProjectedFlow(state) { it.accounts }
    val phones: StateFlow<List<Phone>> = ProjectedFlow(state) { it.phones }

    fun read(): Snapshot = state.value

    /** Writes [next] if the state is still [seen] and [next] is newer; false otherwise. */
    fun tryWrite(seen: Snapshot, next: Snapshot): Boolean = next.version > seen.version && state.compareAndSet(seen, next)

    /** Returns once the state is [next] or newer. */
    fun publish(next: Snapshot) {
        while (true) {
            val seen = read()
            if (seen.version >= next.version) return
            if (tryWrite(seen, next)) return
        }
    }
}

@OptIn(ExperimentalForInheritanceCoroutinesApi::class)
private class ProjectedFlow<S, T>(private val state: StateFlow<S>, private val project: (S) -> T) : StateFlow<T> {
    override val value: T get() = project(state.value)
    override val replayCache: List<T> get() = listOf(value)

    override suspend fun collect(collector: FlowCollector<T>): Nothing {
        var has = false
        var last: Any? = null
        state.collect(
            object : FlowCollector<S> {
                override suspend fun emit(value: S) {
                    val next = project(value)
                    if (!has || next != last) {
                        has = true
                        last = next
                        collector.emit(next)
                    }
                }
            },
        )
    }
}
