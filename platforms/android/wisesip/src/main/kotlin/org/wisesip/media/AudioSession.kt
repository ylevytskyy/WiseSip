package org.wisesip.media

import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock

/** The audio mode of the device, which all audio of the process shares. */
internal interface ModeAccess {
    var mode: Int
}

/**
 * The audio mode while any audio of the process runs, whoever owns it: the first one saves the mode it finds and sets
 * [inCall], the last one puts the saved one back. An audio counts from its [enter] to its [Use.leave], so one that hangs
 * while it opens or closes counts until it comes back. Nobody waits for another's write of the mode, which can hang too:
 * one thread at a time writes, with no lock held, and goes on until the mode is right for those that run now. So the
 * mode can follow a moment after [enter] has returned. A write that fails is logged and fails no audio. To put the mode
 * back is tried [TRIES] times, on the thread that writes, which waits in between (0.3 s in all) and gives up as soon as an
 * audio opens: that one has the mode then, and its close puts back the same one. After the last try only the close of
 * a later audio tries again.
 *
 * What the first one finds is what is put back, whoever has set it. With :wisesip-telecom, Telecom may hold the mode of
 * the call already when it is saved. Nothing here can tell that from a mode of the app's, so a call's mode is put back
 * then.
 */
internal class SharedAudioMode(private val inCall: Int) {
    private val lock = ReentrantLock()

    /** Signalled when [users] has changed while another thread writes. */
    private val changed = lock.newCondition()
    private var users = 0
    private var writing = false

    /** Whether the mode is taken, and what to put back; of the thread that writes. */
    private var taken = false

    /** How often putting it back may still be tried; 0 when there is nothing to put back, or it has been given up. */
    private var triesLeft = 0
    private var saved: Int? = null

    /** One audio's part in the mode, until [leave]. */
    inner class Use(private val access: ModeAccess) {
        private val left = AtomicBoolean()

        fun leave() {
            if (left.compareAndSet(false, true)) change(-1, access)
        }
    }

    fun enter(access: ModeAccess): Use {
        change(1, access)
        return Use(access)
    }

    private fun change(by: Int, access: ModeAccess) {
        lock.withLock {
            users += by
            if (writing) return changed.signalAll()
            writing = true
        }
        while (true) {
            val take = lock.withLock {
                if (triesLeft in 1 until TRIES) awaitAnAudio(FIRST_PAUSE_MS shl (TRIES - 1 - triesLeft))
                (users > 0).also {
                    if (if (it) taken else triesLeft == 0) {
                        writing = false
                        return
                    }
                }
            }
            if (take) {
                take(access)
                triesLeft = TRIES
            } else {
                triesLeft = if (putBack(access)) 0 else triesLeft - 1
            }
            // A write that failed can still have changed the mode, so an audio that opens now takes it again.
            taken = take
        }
    }

    /** Under [lock], which it gives up: until an audio runs, but no longer than [ms]. */
    private fun awaitAnAudio(ms: Long) {
        waitUninterrupted(ms) { left ->
            if (users == 0) changed.awaitNanos(left) // looked at again after an interrupt too
            users > 0
        }
    }

    private fun take(access: ModeAccess) {
        try {
            val found = access.mode
            // Still what a failed write left: not a mode to come back to.
            if (saved == null || found != inCall) saved = found
            access.mode = inCall
        } catch (e: Exception) {
            deviceFailed("the audio mode could not be set", e)
        }
    }

    private fun putBack(access: ModeAccess): Boolean {
        try {
            saved?.let { access.mode = it }
            saved = null
            return true
        } catch (e: Exception) {
            deviceFailed("the audio mode could not be put back", e)
            return false
        }
    }

    private companion object {
        const val TRIES = 5

        /** Twice as long each time, so that all tries end within a stop's wait for the devices. */
        const val FIRST_PAUSE_MS = 20L
    }
}

/** The microphone or the speaker, built and not started. */
internal interface AudioPart {
    fun start()

    /** Takes no more sound and plays none; called once, also when [start] threw. */
    fun stop()

    /** Called once, whatever [stop] did. */
    fun release()
}

/**
 * Starts and stops the speaker and, when asked, the microphone, with the audio mode. No Android classes, so that a JVM
 * test runs this very code; [AudioIo] gives the parts. Each step of a stop is tried whatever the others do.
 */
internal class AudioSession(
    private val shared: SharedAudioMode,
    private val access: ModeAccess,
    /** Null when there is none. */
    private val speaker: () -> AudioPart?,
    private val microphone: () -> AudioPart?,
) {
    /** What runs, in the order in which it stops; null when nothing does. */
    private var parts: List<Pair<String, AudioPart>>? = null
    private var use: SharedAudioMode.Use? = null

    /** False when a part that is asked for cannot be had; after an exception [stop] has to be called. */
    @Synchronized
    fun start(withMicrophone: Boolean): Boolean {
        if (parts != null) return true
        val output = speaker() ?: return false
        val input = try {
            if (withMicrophone) microphone() else null
        } catch (e: Throwable) {
            attempt("release the speaker", output::release)
            throw e
        }
        if (withMicrophone && input == null) {
            attempt("release the speaker", output::release)
            return false
        }
        use = shared.enter(access)
        // Kept before they run: what fails after this is released by stop.
        parts = listOfNotNull(input?.let { "microphone" to it }, "speaker" to output)
        output.start()
        input?.start()
        return true
    }

    @Synchronized
    fun stop() {
        val running = parts ?: return
        parts = null
        for ((name, part) in running) {
            attempt("stop the $name", part::stop)
            attempt("release the $name", part::release)
        }
        use?.leave()
        use = null
    }

    private fun attempt(what: String, step: () -> Unit) {
        try {
            step()
        } catch (e: Throwable) {
            deviceFailed("the audio failed to $what", e)
        }
    }
}
