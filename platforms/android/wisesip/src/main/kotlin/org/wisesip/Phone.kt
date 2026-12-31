package org.wisesip

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.withContext
import org.wisesip.internal.CallSnapshot
import org.wisesip.internal.CoreBridge
import org.wisesip.internal.CoreEvent
import org.wisesip.internal.NativeCoreBridge
import org.wisesip.internal.SystemNetworks
import org.wisesip.internal.PathChange
import org.wisesip.media.CameraDriver
import org.wisesip.media.MediaController
import org.wisesip.media.PictureSink
import org.wisesip.media.PieceOrder
import org.wisesip.media.awaitDevices
import org.wisesip.media.deviceScope
import org.wisesip.media.runner
import org.wisesip.media.VideoFrame
import java.nio.ByteBuffer
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong

/** What [org.wisesip.Accounts] hears of a phone, after the phone has handled it, on the phone's event thread. */
internal interface PhoneObserver {
    fun registration(registration: Registration)

    /** [created]: this event made the call. */
    fun call(call: Call, created: Boolean)

    /** [call] is about to show its ended state, before it does; no phone lock is held. */
    fun callEnding(call: Call) {}

    /** The Bridge's mode of this phone (0 to 3), in its place among the phone's events. */
    fun mode(mode: Int) {}

    /** The phone or one of its calls is on its way to its end, at the app's wish. It must not wait, as a callback may hang up. */
    fun ending() {}

    /**
     * A call of [phone], which this hears of, has become active ([audio]), or the phone sends the pictures of a call now that it did not
     * ([camera]); [call] or [cameraEnabledChanged] follows. No phone lock is held.
     */
    fun requested(phone: Phone, audio: Boolean, camera: Boolean) {}

    /** [Phone.isCameraEnabled] was set; on the thread that set it, no phone lock is held. */
    fun cameraEnabledChanged() {}

    /** The camera whose pictures the phone sends and that is not its own, if any. */
    val camera: CameraDriver? get() = null

    /** A message event of the phone; [Phone.messages] does not get it. */
    fun message(event: MessageEvent) {}
}

/** Which camera [Phone.cameraFacing] picks. */
enum class CameraFacing { Front, Back }

/**
 * One registration and its calls. Stop it with [stop] or [close]; a phone nobody stops keeps
 * its registration and its threads.
 *
 * The session layer calls no Android API; the [context] is only used by the media drivers and to watch the networks.
 * [MediaOptions.Automatic] needs it (the SDK never asks for a permission itself: the app does,
 * and [missingPermissions] says which).
 */
class Phone internal constructor(
    private val media: MediaOptions,
    internal val context: Context?,
    private val core: CoreBridge,
    dispatcher: CoroutineDispatcher = Dispatchers.Default,
    /** The account this phone registers; null for a phone made on a fake Core. */
    val account: Account? = null,
    private val observer: PhoneObserver? = null,
    /** See [Call.home]. */
    private val home: Any? = null,
    /** The devices, for tests; otherwise those that [media] and [context] say. */
    devices: ((run: (() -> Unit) -> Unit) -> MediaController)? = null,
    /** The phone was started with an [EndToEnd]: the end-to-end commands go to the Core, else they throw [PhoneError.WrongState]. */
    private val hasEndToEnd: Boolean = false,
) : AutoCloseable {
    private val mutableRegistration = MutableStateFlow<Registration>(Registration.Registering)
    private val mutableCalls = MutableStateFlow<List<Call>>(emptyList())
    private val mutableActive = MutableStateFlow<Call?>(null)
    private val mutableIncoming = MutableStateFlow<Call?>(null)
    private val mutableCameraEnabled = MutableStateFlow(true)
    private val mutableIncomingCalls = MutableSharedFlow<Call>(extraBufferCapacity = INCOMING_BUFFER)
    private val messageOutcomes = MessageOutcomes()

    /** [messages], for a phone nobody observes: one owned by an [Accounts] hands its message events to it instead. */
    private val messageChannel = Channel<MessageEvent>(Channel.UNLIMITED).apply { if (observer != null) close() }

    /**
     * Guards the writes of [byId], and [live] and [recentlyEnded]; the flows above, but not [registration], are written
     * under it. App code can run under it (an inline collector), so the SDK's own code in the Core's callbacks takes
     * it nowhere: it reads [byId] without it. [startCall] takes it, so an app must not use it in a callback.
     */
    private val lock = Any()
    private val byId = ConcurrentHashMap<Long, Call>()
    private val live = ArrayList<Call>()
    private val recentlyEnded = ArrayDeque<Long>()

    /** Only a picture that the SDK got after this number ([PieceOrder]) is pushed. It only grows. */
    private val picturesFrom = AtomicLong()

    private val scope = CoroutineScope(SupervisorJob() + dispatcher)
    private val collector: Job

    /** The app, or its [Accounts], has asked for the stop: the devices are not for this phone any more. */
    @Volatile
    private var isStopping = false

    /** Makes a reading of the calls and the update that it is for one step. No app code runs under it, and nothing waits. */
    private val mediaLock = Any()

    /** A collector that runs inline must not block or wait: see [calls]. */
    val registration: StateFlow<Registration> get() = mutableRegistration

    /**
     * The calls that are not over.
     *
     * A collector of a flow of this phone or of its calls that runs inline (`Dispatchers.Unconfined`, on the thread
     * that writes the flow) must not block, and must not wait for anything: a stop or a removal, [Call.stats], the end
     * of a call, its mode or any other change. It holds the phone's event thread, and mostly the phone's lock too, so
     * what it waits for may never come. Collect on another dispatcher, or launch what waits.
     */
    val calls: StateFlow<List<Call>> get() = mutableCalls

    /** The call that is calling, ringing or active. A collector that runs inline must not block or wait: see [calls]. */
    val activeCall: StateFlow<Call?> get() = mutableActive

    /** The call that rings here. A collector that runs inline must not block or wait: see [calls]. */
    val incomingCall: StateFlow<Call?> get() = mutableIncoming

    /**
     * Starts a phone for [account] and registers it in the background; [registration] says how
     * that goes. Throws [PhoneException] when the Core refuses the account. [toneHz] non-zero: the
     * phone's microphone is that tone (a test input). [messageTypes]: the Content-Types of the
     * messages the phone accepts (`type/subtype`, parameters are ignored when matching); any other
     * type is refused, and an entry that is not `type/subtype` makes the Core refuse the phone
     * with [PhoneError.InvalidArgument]. [endToEnd]: end-to-end text with the app's key and saved state (see
     * [EndToEnd]); a key that is not 32 bytes, or a state that is empty, damaged or of another key, makes the start
     * throw [PhoneError.InvalidArgument]. [context]: needed with [MediaOptions.Automatic] and for an account with
     * [Account.followsNetworkChanges]; without it these throw [PhoneError.InvalidArgument] too.
     */
    constructor(
        account: Account,
        media: MediaOptions = MediaOptions.Automatic,
        context: Context? = null,
        toneHz: Int = 0,
        messageTypes: List<String> = listOf("text/plain"),
        endToEnd: EndToEnd? = null,
    ) : this(
        media, contextFor(media, context),
        NativeCoreBridge.start(account, PLAYBACK_RATE, toneHz, messageTypes = messageTypes, endToEnd = endToEnd, networks = context?.let(::SystemNetworks)),
        Dispatchers.Default, account, hasEndToEnd = endToEnd != null,
    )

    /**
     * The phone's message events, from its start until it stops (the flow then finishes). It keeps every event until it
     * is collected, so collect it once, for the phone's whole life. A phone that an [Accounts] owns yields nothing here:
     * its message events go to the [Accounts].
     */
    val messages: Flow<MessageEvent> = messageChannel.receiveAsFlow()

    /**
     * Each call that starts ringing here, once; a collector that comes late misses earlier ones. A collector that runs inline must not block or wait: see [calls].
     */
    val incomingCalls: SharedFlow<Call> get() = mutableIncomingCalls

    @Volatile
    var isMuted: Boolean = false
        set(value) {
            field = value
            ignoringRefusal { core.setMuted(value) }
        }

    /**
     * Whether pictures are sent. It waits for nothing, neither for a picture that is being pushed nor for the camera to
     * close, and may be set in a callback of the Core. Once it is set, no picture of the phone's camera, or of the shared
     * one of an [Accounts], is handed to the Core for this phone while it is false, and once it is true none that the SDK
     * got before; except that the one that was already being handed over at that moment can still go out.
     */
    var isCameraEnabled: Boolean
        get() = mutableCameraEnabled.value
        set(value) {
            var wasEnabled: Boolean
            do {
                wasEnabled = mutableCameraEnabled.value
                // Before the new value can be seen. Nobody gets this phone's pictures yet.
                if (value && !wasEnabled) newPicturesOnly()
            } while (!mutableCameraEnabled.compareAndSet(wasEnabled, value))
            ignoringRefusal { core.setCameraEnabled(value) }
            // A call that becomes active meanwhile sees the new value, or this sees the call.
            if (value && !wasEnabled && wantsCamera) request(audio = false, camera = true)
            refreshMedia()
            observer?.cameraEnabledChanged()
        }

    /** [MediaOptions.Automatic]: which camera is used; a device without it uses the one it has. */
    @Volatile
    var cameraFacing: CameraFacing = CameraFacing.Front
        set(value) {
            field = value
            mediaController?.setFacing(value)
        }

    /** Where the phone's own microphone pushes. */
    internal val soundSink: (ShortArray) -> Unit = { samples ->
        ignoringRefusal { core.pushAudio(samples, samples.size, PLAYBACK_RATE, 1) }
    }

    /** Where the phone's own camera pushes. */
    internal val pictureSink = PictureSink { got, format, width, height, rotation, planes, strides ->
        if (takesPicture(got)) pushVideo(format, width, height, rotation, planes, strides)
    }

    private val mediaController: MediaController? =
        if (devices != null) {
            devices(deviceScope(dispatcher).runner())
        } else if (context != null && media != MediaOptions.Custom) {
            MediaController.system(
                media, context,
                pushAudio = soundSink,
                pushVideo = pictureSink,
                run = deviceScope(dispatcher).runner(),
            )
        } else {
            null
        }

    /** [isCameraEnabled] as a flow, for :wisesip-ui; it can be written in a callback of the Core, so never for an inline collector. */
    internal val cameraEnabled: StateFlow<Boolean> get() = mutableCameraEnabled

    /** The camera whose pictures this phone sends, its own or its [Accounts]'; null when the SDK opens none for it. */
    internal val camera: CameraDriver? get() = mediaController?.camera ?: observer?.camera

    /** Sends the call's sound to [route] (Telecom's choice, from :wisesip-telecom); nothing without a media controller. */
    internal fun setAudioRoute(route: org.wisesip.media.AudioOutput) {
        mediaController?.setRoute(route)
    }

    /**
     * [MediaOptions.Custom]: received audio, mono, on the Core's audio thread. It may use [pushAudio], [pushVideo],
     * [isMuted] and [isCameraEnabled], and the commands of a [Call]. It must not call [startCall] or [dial], which can
     * wait for a lock that a collector holds. It must not make a [Phone] or an [Accounts], nor call `add`, `merge`, `split`, `focus` or `hold` of an [Accounts]: the Core takes none of these
     * inside a callback (`pushAudio` it does). Nor may it wait, itself or through another thread, for a stop or a removal,
     * [Call.stats], a change of a call ([dial]) or any other callback, of whichever phone; nor take a lock that some
     * thread holds across a stop or [Call.stats], or while it waits for a callback. Hand such work to
     * another thread and return.
     */
    @Volatile
    var onAudio: ((samples: ShortArray, sampleRate: Int) -> Unit)? = null

    init {
        core.onAudio = { _, samples, rate ->
            mediaController?.play(samples, rate)
            onAudio?.invoke(samples, rate)
        }
        core.onVideo = { call, frame ->
            val target = byId[call]
            if (target != null) VideoFrame.retain(frame)?.let(target::deliver)
        }
        collector = scope.launch { core.events.collect(::handle) }
        collector.invokeOnCompletion {
            messageOutcomes.close()
            messageChannel.close()
            scope.cancel()
        }
        if (media == MediaOptions.Synthetic) {
            try {
                core.setInputs(TONE, SYNTHETIC_CAMERA)
            } catch (e: PhoneException) {
                runCatching { core.requestStop() }.onFailure(e::addSuppressed)
                throw e
            }
        }
    }

    /**
     * Dials [target]; the call is [CallState.Calling] until the Core says more. Throws [PhoneException]. Never call it
     * in a callback of the Core ([onAudio], [Accounts.onAudio], an inline collector of [Call.videoFrames]): it can wait
     * for the phone's lock, which an inline collector may hold, and it runs the inline collectors of [calls] and
     * [activeCall].
     */
    fun startCall(target: String, video: Boolean = true): Call {
        val id = core.dial(target, video)
        // The created event may have come before dial returned: then the call exists already.
        return synchronized(lock) {
            byId[id] ?: Call(id, Direction.Outgoing, target, "", video, core, account, home, ::hungUp, ::beforePictures).also {
                byId[id] = it
                live += it
                publish()
            }
        }
    }

    /**
     * Replaces the ICE servers, all of them (the passwords of TURN servers often expire). Calls that begin from now on ask
     * the new ones; a call that has begun keeps what it got from the old ones. An empty list leaves the phone without a
     * server. [account] stays as the phone was started, and so does what the app has saved of it. No effect with
     * [Ice.Off]. Throws [PhoneException]: [PhoneError.InvalidArgument] for a host that is neither an address nor a name, a
     * port that is none, and a TURN server without a user or password; [PhoneError.Unsupported] for a second
     * [IceServer.Kind.Stun]; [PhoneError.Stopped] after a stop. An error changes nothing.
     */
    fun setIceServers(servers: List<IceServer>) = core.setIceServers(servers)

    /**
     * Sends a message (a SIP MESSAGE) of [body] to [to] ("1003" or a sip: URI) and returns when the far end has taken it.
     * Works during a call. Throws [PhoneException] when the Core refuses it at once ([PhoneError.InvalidArgument] for an
     * empty or too long body, a [contentType] that is not `type/subtype`, or a NUL in [to] or [contentType];
     * [PhoneError.NotRegistered]; [PhoneError.Stopped]), and [MessageFailure] when it was sent and not taken, or when the
     * phone stops before the answer. Cancelling the caller cancels only the wait: the message goes out all the same and
     * its outcome is dropped. Nothing is logged or kept of the body.
     */
    suspend fun sendMessage(to: String, contentType: String, body: ByteArray): MessageReceipt {
        val id = withContext(Dispatchers.IO) { core.sendMessage(to, contentType, body) }
        return messageOutcomes.outcome(MessageId(id))
    }

    /**
     * Sends an end-to-end encrypted [text] to [to] ("1002", "1002@host" or a sip: URI) and returns when the PBX has
     * taken it ([MessageEvent.Delivered] on [messages] comes when the far end has decrypted it, and can come before this
     * returns: keep delivered ids not yet known). Throws [PhoneException]: [PhoneError.WrongState] on a phone started
     * without [EndToEnd], and while a key change of the peer awaits the app's decision ([MessageEvent.KeyChanged];
     * [acceptIdentity] or [rejectIdentity] first), nothing is sent then; [PhoneError.InvalidArgument] for an empty or too
     * long text, a peer that is not one, or a NUL in either; [PhoneError.NotRegistered]; [PhoneError.Stopped]. Throws
     * [MessageFailure] when the text did not go, or when the phone stops before the answer. The Core waits for the
     * app's [EndToEnd.save] during the call, which runs on [Dispatchers.IO]. Cancelling the caller cancels only the
     * wait: the text goes out all the same. Nothing is logged or kept of the text.
     */
    suspend fun sendMessage(to: String, text: String): MessageReceipt {
        if (!hasEndToEnd) throw PhoneException(PhoneError.WrongState)
        val id = withContext(Dispatchers.IO) { core.e2eSendText(to, text) }
        return messageOutcomes.outcome(MessageId(id), encrypted = true)
    }

    /**
     * Trusts the identity [safetyNumber] names for [peer], after a [MessageEvent.KeyChanged] for it: the texts the Core
     * held are raised on [messages] and sending to the peer works again. [peer] is as the event gave it or the bare
     * user; spaces in [safetyNumber] do not matter. Throws [PhoneException]: [PhoneError.InvalidArgument] for a safety
     * number that names no identity awaiting a decision (also one decided already), and when the Core cannot start a
     * session with the accepted key (the decision is spent all the same: do not ask again for it);
     * [PhoneError.WrongState] on a phone without [EndToEnd]; [PhoneError.NotRegistered]; [PhoneError.Stopped]. The Core
     * waits for the app's [EndToEnd.save] during the call, which runs on [Dispatchers.IO].
     */
    suspend fun acceptIdentity(peer: String, safetyNumber: String) {
        if (!hasEndToEnd) throw PhoneException(PhoneError.WrongState)
        withContext(Dispatchers.IO) { core.e2eAcceptIdentity(peer, safetyNumber) }
    }

    /**
     * Turns the identity [safetyNumber] names for [peer] down: its held texts are dropped and the identity trusted
     * before stays. Errors and threads as [acceptIdentity].
     */
    suspend fun rejectIdentity(peer: String, safetyNumber: String) {
        if (!hasEndToEnd) throw PhoneException(PhoneError.WrongState)
        withContext(Dispatchers.IO) { core.e2eRejectIdentity(peer, safetyNumber) }
    }

    /**
     * The safety number (12 groups of 5 digits, 71 characters) of the identity trusted for [peer], to compare with the
     * peer's own by voice or in person. Throws [PhoneException]: [PhoneError.InvalidArgument] for a peer with no trusted
     * identity, [PhoneError.WrongState] on a phone without [EndToEnd], [PhoneError.NotRegistered], [PhoneError.Stopped].
     * Runs on the caller's thread and may wait there for an [EndToEnd.save] that runs or is queued; never call it from
     * the save ([PhoneError.InCallback]).
     */
    fun safetyNumber(peer: String): String {
        if (!hasEndToEnd) throw PhoneException(PhoneError.WrongState)
        return core.e2eSafetyNumber(peer)
    }

    /**
     * The end-to-end state now, sealed with the key of the start: pass it as [EndToEnd.state] of the next start. To keep
     * the state, keep what [EndToEnd.save] is given instead; this may be newer, never older. Errors and waiting as
     * [safetyNumber]. The blob is the app's: the SDK keeps and logs none of it.
     */
    fun exportEndToEndState(): ByteArray {
        if (!hasEndToEnd) throw PhoneException(PhoneError.WrongState)
        return core.e2eExport()
    }

    /** Whether the outcome of the message [id] has come and waits for its [sendMessage] to ask. For tests. */
    internal fun holdsMessageOutcome(id: Long) = messageOutcomes.holdsOutcome(MessageId(id))

    /** [startCall], then [Call.awaitConnected]. */
    suspend fun dial(target: String, video: Boolean = true): Call =
        startCall(target, video).also { it.awaitConnected() }

    /** [MediaOptions.Custom]: audio from the app, 16-bit mono or interleaved stereo. */
    fun pushAudio(samples: ShortArray, sampleRate: Int, channels: Int) =
        core.pushAudio(samples, samples.size / channels.coerceAtLeast(1), sampleRate, channels)

    /**
     * [MediaOptions.Custom]: one picture; [planes] and [strides] as the [format] needs, direct
     * buffers. Each plane is read from its buffer's `position()` to its `limit()` (the buffers'
     * positions do not change), and must hold `stride * (rows - 1)` plus one row of picture bytes;
     * a shorter plane is refused with [PhoneError.InvalidArgument].
     */
    fun pushVideo(
        format: PixelFormat,
        width: Int,
        height: Int,
        rotation: Int,
        planes: List<ByteBuffer>,
        strides: List<Int>,
    ) {
        val plane0 = planes.getOrNull(0) ?: throw PhoneException(PhoneError.InvalidArgument)
        core.pushVideo(
            format.code, width, height, rotation,
            plane0, strides.getOrElse(0) { 0 },
            planes.getOrNull(1), strides.getOrElse(1) { 0 },
            planes.getOrNull(2), strides.getOrElse(2) { 0 },
        )
    }

    /**
     * The runtime permissions the app has still to ask the user for, for [MediaOptions.Automatic]
     * (`RECORD_AUDIO` and `CAMERA`). Without them a call stays up with silence or without pictures.
     */
    fun missingPermissions(): List<String> {
        val held = context ?: return emptyList()
        if (media != MediaOptions.Automatic) return emptyList()
        return listOf(Manifest.permission.RECORD_AUDIO, Manifest.permission.CAMERA)
            .filter { held.checkSelfPermission(it) != PackageManager.PERMISSION_GRANTED }
    }

    /**
     * Stops the phone and suspends until the Core's stopped event has been handled and its own devices have closed
     * (a device that does not close within a second is logged, and not waited for). Throws [IllegalStateException] when
     * the system has no thread for the stop: the phone still runs then, with its devices closed, and the next stop or
     * [close] tries again.
     */
    suspend fun stop() {
        val devices = beginStop()
        core.stop()
        collector.join()
        awaitDevices(devices)
    }

    /**
     * Stops the phone without waiting for that, nor for the devices, which begin to close. As with [stop], no picture
     * of its camera, or of the shared one of an [Accounts], is handed to the Core for this phone once this has returned,
     * except one that was already being handed over. Throws as [stop] does when there is no thread for it.
     */
    override fun close() {
        beginStop()
        core.requestStop()
    }

    private fun beginStop(): List<Deferred<Unit>> {
        isStopping = true
        val devices = mediaController?.stopAll().orEmpty()
        observer?.ending()
        return devices
    }

    /** A call has been hung up. Waits for nothing, since a callback may hang up. */
    private fun hungUp() {
        observer?.ending()
        refreshMedia()
    }

    private fun handle(event: CoreEvent) {
        when (event) {
            is CoreEvent.RegistrationChanged -> {
                mutableRegistration.value = event.registration
                observer?.registration(event.registration)
            }
            is CoreEvent.CallChanged -> {
                // The mode of a call is idle before its ended state can be seen.
                if (event.call.state is CallState.Ended) {
                    synchronized(lock) { byId[event.call.id] }?.let { observer?.callEnding(it) }
                }
                beforeMedia(event.call)
                val applied = synchronized(lock) { apply(event.call, event.path) }
                observer?.requested(this, applied.audio, applied.camera)
                observer?.call(applied.call, applied.created)
            }
            is CoreEvent.BridgeMode -> observer?.mode(event.mode)
            is CoreEvent.MessageSent -> {
                val id = MessageId(event.id)
                messageOutcomes.settle(id, Result.success(MessageReceipt(id, event.status)), event.encrypted)
            }
            is CoreEvent.MessageFailed -> {
                val id = MessageId(event.id)
                messageOutcomes.settle(id, Result.failure(MessageFailure(id, event.status, event.reason)), event.encrypted)
            }
            is CoreEvent.MessageReceived -> raise(MessageEvent.Received(event.message))
            is CoreEvent.EndToEndEvent -> raise(event.event)
            CoreEvent.Stopped -> {
                messageOutcomes.close()
                messageChannel.close()
                mediaController?.stopAll()
            }
        }
    }

    private fun raise(event: MessageEvent) {
        messageChannel.trySend(event)
        observer?.message(event)
    }

    /** No picture that the SDK has got so far is pushed for this phone, except one whose push has its check behind it. */
    private fun newPicturesOnly() {
        val now = PieceOrder.next()
        picturesFrom.updateAndGet { maxOf(it, now) }
    }

    /**
     * Just before something that can let a far end see this phone's pictures. It waits for nothing. When one of the
     * phone's calls gets them already, the picture in hand is that one's too, and is not dropped for another.
     */
    internal fun beforePictures() {
        if (calls.value.none { it.getsPictures }) newPicturesOnly()
    }

    /**
     * Whether a picture that the SDK [got] then is for this phone. Asked just before its push, after all that can wait;
     * takes no lock. What allows pictures is read before the number, which is written first.
     */
    internal fun takesPicture(got: Long) = wantsCamera && got > picturesFrom.get()

    /**
     * Before [snapshot] can be seen: a picture that the SDK got before a call became active, or had video, is not for
     * it. The Core has started the call's media before it tells that, so what comes after this is new for it.
     */
    private fun beforeMedia(snapshot: CallSnapshot) {
        if (snapshot.state != CallState.Active || !snapshot.video) return
        val known = byId[snapshot.id]
        if (known?.state?.value != CallState.Active || !known.hasVideo.value) beforePictures()
    }

    private fun request(audio: Boolean, camera: Boolean) {
        mediaController?.request(audio, camera)
        observer?.requested(this, audio, camera)
    }

    /** The devices follow the call that is active: audio for any, the camera for one with video. */
    private fun refreshMedia() {
        val controller = mediaController ?: return
        synchronized(mediaLock) {
            val live = calls.value.firstOrNull { it.usesDevices }
            controller.update(live?.id, live?.hasVideo?.value ?: false, isCameraEnabled)
        }
    }

    /** The Core's pointer of this phone, which the Bridge's events name it by; 0 when it has none. */
    internal val phoneKey: Long get() = core.phoneKey

    /** Puts a mode after the events this phone has been told and not handled yet; false once it has stopped. */
    internal fun postMode(mode: Int) = core.post(CoreEvent.BridgeMode(mode))

    /** Whether a call of this phone needs the audio devices ([Call.usesDevices]). Takes no lock. */
    internal val wantsAudio: Boolean
        get() = !isStopping && calls.value.any { it.usesDevices }

    /** Whether one needs the camera: it has video, and the phone's camera is on. Takes no lock. */
    internal val wantsCamera: Boolean
        get() = !isStopping && isCameraEnabled && calls.value.any { it.usesDevices && it.hasVideo.value }

    /** See [CoreBridge.withKey]. */
    internal fun withKey(command: (Long) -> Unit) = core.withKey(command)

    /** Whether [call] is, or was, a call of this phone (not of another one for the same account). */
    internal fun owns(call: Call) = call.isOn(core)

    /**
     * Whether [call] is this phone's current call, the one a Bridge command may name: the newest active call, else
     * the newest that has not ended. Takes no lock.
     */
    internal fun isCurrent(call: Call): Boolean {
        val live = calls.value.filter { !it.isEnding && it.state.value !is CallState.Ended }
        val current = live.filter { it.state.value == CallState.Active }.maxByOrNull { it.id } ?: live.maxByOrNull { it.id }
        return current === call
    }

    /**
     * The call that a mode of the Bridge is of. The Core tells a mode only of a call that it has told as answered, so
     * that is the newest active one, also beside a dial that the Core is about to end; a mode that came before its call
     * is for the one that becomes active. Takes no lock.
     */
    internal val modeCall: Call?
        get() = calls.value.filter { !it.isEnding && it.state.value == CallState.Active }.maxByOrNull { it.id }
            ?: activeCall.value?.takeIf { !it.isEnding }

    /** What an event did: whether it [created] its call, and what that call asks for now ([PhoneObserver.requested]). */
    private class Applied(val call: Call, val created: Boolean, val audio: Boolean, val camera: Boolean)

    /** Under [lock]. */
    private fun apply(snapshot: CallSnapshot, path: PathChange?): Applied {
        var call = byId[snapshot.id]
        val created = call == null
        if (call == null) {
            call = Call(
                snapshot.id, snapshot.direction, snapshot.remote, snapshot.sipCallId, snapshot.video, core, account, home,
                ::hungUp, ::beforePictures,
            )
            byId[snapshot.id] = call
            live += call
        }
        val hadAudio = call.usesDevices
        val hadVideo = hadAudio && call.hasVideo.value
        call.update(snapshot, path)
        if (snapshot.state is CallState.Ended && live.remove(call)) {
            recentlyEnded += snapshot.id
            if (recentlyEnded.size > KEEP_ENDED) byId.remove(recentlyEnded.removeFirst())
        }
        publish()
        val audio = call.usesDevices && !hadAudio
        val camera = call.usesDevices && call.hasVideo.value && !hadVideo && isCameraEnabled
        mediaController?.request(audio, camera)
        refreshMedia()
        if (created && snapshot.state == CallState.Incoming) mutableIncomingCalls.tryEmit(call)
        return Applied(call, created, audio, camera)
    }

    /** Under [lock]: the lists after every change. */
    private fun publish() {
        mutableCalls.value = live.toList()
        mutableActive.value = live.firstOrNull {
            val state = it.state.value
            state == CallState.Calling || state == CallState.Ringing || state == CallState.Active
        }
        mutableIncoming.value = live.firstOrNull { it.state.value == CallState.Incoming }
    }

    private inline fun ignoringRefusal(command: () -> Unit) {
        try {
            command()
        } catch (_: PhoneException) {
            // The phone is stopped; the switch has no meaning any more.
        }
    }

    companion object {
        /**
         * Starts a phone and suspends until it is registered. Throws [PhoneException] when the
         * Core refuses the account or the registration fails with no SIP answer ([PhoneError.NotRegistered]),
         * and [RegistrationFailedException] (status, reason) when the registrar refuses; the phone is
         * stopped then, and also when the caller is cancelled. [endToEnd] as for the constructor.
         */
        suspend fun register(
            account: Account,
            media: MediaOptions = MediaOptions.Automatic,
            context: Context? = null,
            endToEnd: EndToEnd? = null,
        ): Phone {
            val phone = Phone(account, media, context, endToEnd = endToEnd)
            try {
                val reached = phone.registration.first { it !is Registration.Registering }
                if (reached is Registration.Failed && reached.status != null) {
                    throw RegistrationFailedException(reached.status, reached.reason)
                }
                if (reached !is Registration.Registered) throw PhoneException(PhoneError.NotRegistered)
            } catch (e: Throwable) {
                runCatching { phone.close() }.onFailure(e::addSuppressed)
                throw e
            }
            return phone
        }

        /** Automatic media drives the device, which needs a [context]; refused before the Core starts. */
        private fun contextFor(media: MediaOptions, context: Context?): Context? {
            if (media == MediaOptions.Automatic && context == null) throw PhoneException(PhoneError.InvalidArgument)
            return context
        }

        private const val PLAYBACK_RATE = 48_000
        private const val INCOMING_BUFFER = 16
        private const val KEEP_ENDED = 16
        private const val TONE = 1
        private const val SYNTHETIC_CAMERA = 1
    }
}
