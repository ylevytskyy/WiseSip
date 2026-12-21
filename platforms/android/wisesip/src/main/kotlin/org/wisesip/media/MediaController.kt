package org.wisesip.media

import android.Manifest
import android.content.Context
import org.wisesip.CameraFacing
import org.wisesip.MediaOptions
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import java.util.logging.Level
import java.util.logging.Logger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.withTimeoutOrNull

/** The speaker and, when asked, the microphone. */
internal interface AudioDriver {
    /** Starts the speaker, and the microphone when [microphone]; false when the device could not start. */
    fun start(microphone: Boolean): Boolean
    fun stop()

    /** Mono 16-bit samples from the Core, on the Core's audio thread; never waits. */
    fun play(samples: ShortArray, sampleRate: Int)

    /** Where the speaker's sound goes while the driver runs, and from its next start; [AudioOutput.Default] lets the system choose. */
    fun setRoute(route: AudioOutput) = Unit
}

/** The camera. */
internal interface CameraDriver {
    /** Starts capturing; false when the device could not start. */
    fun start(): Boolean
    fun stop()

    /** Asked for anew while it runs: takes the process's camera again if another has taken it, and else changes nothing. */
    fun reclaim()
    fun setFacing(facing: CameraFacing)
}

/**
 * What keeps the process in the foreground while a call is active: a locked Android phone runs a process without a
 * foreground service in the background, where its threads wake up late.
 */
internal interface CallKeeper {
    /** Starts it; false when the system refused (Android 12 and later refuse it to an app in the background). */
    fun start(): Boolean
    fun stop()
}

/** A driver failed at [what]: that is told in the log only, and is nobody's result. */
internal fun deviceFailed(what: String, cause: Throwable?) {
    Logger.getLogger("WiseSip").log(Level.WARNING, what, cause)
}

/** Waits for [refreshed] (see [DeviceSwitch.refresh]), but no longer than [DEVICES_WAIT_MS]: a device may never close. */
internal suspend fun awaitDevices(refreshed: List<Deferred<Unit>>) {
    if (withTimeoutOrNull(DEVICES_WAIT_MS) { refreshed.awaitAll() } == null) {
        deviceFailed("a device has not closed after $DEVICES_WAIT_MS ms; what waited for it goes on", null)
    }
}

/** Twice what the audio takes at most to close (`AudioIo` waits 500 ms for its microphone thread). */
private const val DEVICES_WAIT_MS = 1_000L

/** The audio, the camera and the [CallKeeper]. */
private const val DEVICES = 3

/**
 * Where the devices of one phone, or of one [org.wisesip.Accounts], open and close. They can take long or hang, so it is
 * not on the threads that the SDK's own work needs, nor on those of [Dispatchers.IO], which the app can keep busy: a
 * view of it with a limit of its own has threads of its own. That limit is one thread for each device, as a
 * [DeviceSwitch] runs one pass at a time: a device that hangs keeps one thread, and no number of them, here or on other
 * phones, keeps another device waiting. A dispatcher that a test has chosen is used as it is.
 */
internal fun deviceScope(dispatcher: CoroutineDispatcher) = CoroutineScope(
    SupervisorJob() + if (dispatcher === Dispatchers.Default) Dispatchers.IO.limitedParallelism(DEVICES) else dispatcher,
)

/**
 * Opens the speaker, and the microphone with it when [microphone] says so. A microphone that cannot be had, whether the
 * driver says so or throws, or its permission is missing, leaves the speaker: silence goes out and the far end is heard.
 */
internal fun openAudio(driver: AudioDriver, microphone: () -> Boolean): Boolean {
    val wanted = try {
        microphone()
    } catch (e: Exception) {
        deviceFailed("the microphone's permission could not be asked", e)
        false
    }
    if (wanted) {
        try {
            if (driver.start(true)) return true
        } catch (e: Exception) {
            deviceFailed("the microphone failed to open; the speaker is tried alone", e)
        }
        try {
            driver.stop() // what is half open
        } catch (e: Exception) {
            deviceFailed("the audio failed to close before the speaker is tried alone", e)
        }
    }
    return driver.start(false)
}

/**
 * Runs a body in this scope; on the caller's thread when the scope takes no more work, so that the devices still close.
 * The body sees no interrupt flag. On a thread of the pool, which the app's jobs use too, it is a job of its own: a flag
 * that an ended job left is for nobody, and is cleared before and after it, as [java.util.concurrent.ThreadPoolExecutor]
 * does. On the caller's thread the flag is the caller's and is set again.
 */
internal fun CoroutineScope.runner(): (() -> Unit) -> Unit = { body ->
    val begun = AtomicBoolean()
    val caller = Thread.currentThread()
    var isInCall = true // for the caller's thread only
    val once = {
        if (begun.compareAndSet(false, true)) {
            if (Thread.currentThread() === caller && isInCall) {
                hidingInterrupt(body)
            } else {
                Thread.interrupted()
                try {
                    body()
                } finally {
                    Thread.interrupted()
                }
            }
        }
    }
    try {
        async { once() }.invokeOnCompletion { once() }
    } catch (_: RejectedExecutionException) {
        once()
    } finally {
        isInCall = false
    }
}

/**
 * One device, opened once when it becomes wanted and closed once when it stops being wanted. A [request] counts also when
 * the wish is the same before and after it, as wishes merge and one of two calls can keep the device wanted: it opens a
 * device whose open had failed, and one that is open is told of it by [again]. Without one, an open that failed is tried
 * again only when something was asked while it failed, and at most [RETRIES] times for a request, so that what is asked
 * again and again opens nothing again and again. [refresh] never waits for the device: [run] does the work elsewhere, one pass at a
 * time however many ask, so a device that is stuck holds one thread and no other device. What is asked while a pass
 * runs is one wish, the newest, with one completion. A driver that throws is logged; after an open that threw the
 * device is closed, as it may be half open. [settle] runs in every pass that leaves the device open.
 */
internal class DeviceSwitch(
    private val name: String,
    private val run: (() -> Unit) -> Unit,
    private val open: () -> Boolean,
    private val close: () -> Unit,
    private val settle: () -> Unit = {},
    private val again: () -> Unit = {},
) {
    private class Request(var wanted: () -> Boolean) {
        val done = CompletableDeferred<Unit>()
    }

    private val lock = Any()

    /** Under [lock], as its wish is: what the next pass is for; null when nothing has been asked since the last began. */
    private var next: Request? = null
    private var busy = false

    private val requests = AtomicLong()

    /** The last wish that was acted on, and the requests that had been made then; for the running pass only. */
    private var acted = false
    private var followed = 0L

    /** How often an open has been tried again since the wish changed or a request came; for the running pass only. */
    private var retries = 0

    @Volatile
    var isOpen = false
        private set

    /** The device is asked for anew: a new call, or a switch that went on. A [refresh] has to come after it. */
    fun request() {
        requests.incrementAndGet()
    }

    /**
     * Follows [wanted], which is read when its pass runs: the last pass reads the newest, so the device never stays
     * open after the last wish. Completes when a pass that began after this call is over.
     */
    fun refresh(wanted: () -> Boolean): Deferred<Unit> {
        val idle: Boolean
        val done = synchronized(lock) {
            val request = next?.also { it.wanted = wanted } ?: Request(wanted).also { next = it }
            idle = !busy
            busy = true
            request.done
        }
        if (idle) run(::passes)
        return done
    }

    private fun passes() {
        while (true) {
            val due = synchronized(lock) {
                val request = next
                next = null
                if (request == null) busy = false
                request
            } ?: return
            follow(due.wanted)
            due.done.complete(Unit)
        }
    }

    private fun follow(wanted: () -> Boolean) {
        val made = requests.get() // before the wish: a request that comes now has a pass of its own
        val want = attempt("look whether it is wanted", wanted) ?: return
        val anew = made != followed
        followed = made
        if (!want || anew) retries = 0
        if (want && isOpen) {
            if (anew) attempt("open again", again)
        } else if (want != acted || (want && anew)) {
            acted = want
            if (want) {
                val opened = attempt("open", open)
                if (opened == null) attempt("close after it failed to open", close)
                isOpen = opened == true
                if (!isOpen && retries < RETRIES && synchronized(lock) { next != null }) {
                    retries++
                    acted = false
                }
            } else if (isOpen) {
                isOpen = false
                attempt("close", close)
            }
        }
        if (isOpen) attempt("settle", settle)
    }

    /** What [action] gives; null when it threw. */
    private fun <T : Any> attempt(what: String, action: () -> T): T? = try {
        action()
    } catch (e: Throwable) {
        deviceFailed("the $name failed to $what", e)
        null
    }

    private companion object {
        const val RETRIES = 3
    }
}

/** The switch of the camera [camera], which another capture of the process can take while it is open. */
internal fun cameraSwitch(camera: CameraDriver?, run: (() -> Unit) -> Unit) = DeviceSwitch(
    "camera", run,
    open = { camera?.start() ?: false },
    close = { camera?.stop() },
    again = { camera?.reclaim() },
)

/**
 * Starts and stops the devices of one phone as its call changes. `Automatic`: the microphone and the
 * speaker while a call is active, the camera while that call has video and the camera is enabled.
 * `Synthetic`: the speaker only (the Core makes the tone and the pictures). `Custom`: nothing.
 * A missing permission leaves the call up: without the microphone the speaker still plays, without
 * the camera nothing is sent. Each device has a [DeviceSwitch] of its own; no call here waits for a device.
 */
internal class MediaController(
    private val mode: MediaOptions,
    private val audio: AudioDriver?,
    val camera: CameraDriver?,
    private val hasPermission: (String) -> Boolean,
    /** Where the devices open and close. */
    run: (() -> Unit) -> Unit = { it() },
) {
    private class Wish(val audio: Boolean, val camera: Boolean)

    private val lock = Any()
    private var closed = false

    @Volatile
    private var wish = Wish(audio = false, camera = false)

    @Volatile
    private var route = AudioOutput.Default

    /** The route that the driver has been given since it started; of the audio's passes, so the routes go in order. */
    private var routed = AudioOutput.Default

    private val audioSwitch = DeviceSwitch(
        "audio", run,
        open = {
            routed = AudioOutput.Default
            audio != null && openAudio(audio) {
                mode == MediaOptions.Automatic && hasPermission(Manifest.permission.RECORD_AUDIO)
            }
        },
        close = { audio?.stop() },
        settle = ::applyRoute,
    )
    private val cameraSwitch = cameraSwitch(camera, run)

    /** A call has become active ([audio]), or one sends pictures now that did not ([camera]); an [update] follows. */
    fun request(audio: Boolean, camera: Boolean) {
        if (audio) audioSwitch.request()
        if (camera) cameraSwitch.request()
    }

    /**
     * [liveCall] is the id of the call that is active, if any. Returns what completes when each device has followed.
     */
    fun update(liveCall: Long?, video: Boolean, cameraEnabled: Boolean): List<Deferred<Unit>> {
        synchronized(lock) {
            val live = liveCall != null && !closed
            val before = wish
            wish = Wish(live, live && video && cameraEnabled)
            request(wish.audio && !before.audio, wish.camera && !before.camera)
        }
        return listOf(
            cameraSwitch.refresh {
                mode == MediaOptions.Automatic && camera != null && wish.camera && hasPermission(Manifest.permission.CAMERA)
            },
            refreshAudio(),
        )
    }

    private fun refreshAudio() = audioSwitch.refresh { mode != MediaOptions.Custom && audio != null && wish.audio }

    /** Stops the devices for good: the phone stops, and what is still told of its calls starts none again. */
    fun stopAll(): List<Deferred<Unit>> {
        synchronized(lock) { closed = true }
        return update(liveCall = null, video = false, cameraEnabled = false)
    }

    fun setFacing(facing: CameraFacing) {
        camera?.setFacing(facing)
    }

    /**
     * The output the speaker plays to: handed to the driver while it runs, and again each time it starts. It waits for
     * no device: a pass of the audio hands it over, so a newer route is never replaced by an older one.
     */
    fun setRoute(route: AudioOutput) {
        this.route = route
        refreshAudio()
    }

    private fun applyRoute() {
        val wanted = route
        if (wanted == routed) return
        routed = wanted
        audio?.setRoute(wanted)
    }

    /** Received audio from the Core: played while the speaker runs. */
    fun play(samples: ShortArray, sampleRate: Int) {
        if (audioSwitch.isOpen) audio?.play(samples, sampleRate)
    }

    internal companion object {
        /** The controller of a phone that has a [context]: the real microphone, speaker and camera. */
        fun system(
            mode: MediaOptions,
            context: Context,
            pushAudio: (ShortArray) -> Unit,
            pushVideo: PictureSink,
            run: (() -> Unit) -> Unit,
        ): MediaController = MediaController(
            mode,
            AudioIo(context, pushAudio),
            if (mode == MediaOptions.Automatic) CameraCapture(context, pushVideo) else null,
            { context.checkSelfPermission(it) == android.content.pm.PackageManager.PERMISSION_GRANTED },
            run,
        )
    }
}
