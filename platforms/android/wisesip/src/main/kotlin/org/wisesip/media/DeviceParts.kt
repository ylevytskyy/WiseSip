package org.wisesip.media

import java.util.concurrent.Executor
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit

/**
 * Runs [body] with this thread's interrupt flag hidden, and sets it again: the flag is for the code that the thread
 * belongs to, and changes nothing in the SDK. One that comes meanwhile stays too.
 */
internal inline fun <T> hidingInterrupt(body: () -> T): T {
    val wasInterrupted = Thread.interrupted()
    try {
        return body()
    } finally {
        if (wasInterrupted) Thread.currentThread().interrupt()
    }
}

/**
 * Waits for at most [ms]: [wait] is given the nanoseconds that are left, again and again until it says that it is over.
 * An interrupt does not shorten it, and is there afterwards.
 */
internal inline fun waitUninterrupted(ms: Long, wait: (Long) -> Boolean) {
    val until = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(ms)
    var interrupted = false
    while (true) {
        val left = until - System.nanoTime()
        if (left <= 0) break
        try {
            if (wait(left)) break
        } catch (_: InterruptedException) {
            interrupted = true
        }
    }
    if (interrupted) Thread.currentThread().interrupt()
}

/** The calls of a recorder that [microphonePart] makes: an `AudioRecord`, or a test's. */
internal interface Recorder {
    fun start()

    /** Blocks until [piece] is full; how much it read, or an error (0 or less). */
    fun read(piece: ShortArray): Int
    fun stop()
    fun release()
}

/** The microphone [input], in pieces of [size], each given to [push] on a thread of its own while its run is the newest. */
internal fun microphonePart(input: Recorder, size: Int, runs: DeviceRuns, push: (ShortArray) -> Unit): AudioPart =
    object : AudioPart {
        private var reader: Thread? = null

        override fun start() {
            val run = runs.begin()
            input.start()
            reader = Thread({ readPieces(size, input::read, run, push) }, "wisesip-microphone").also { it.start() }
        }

        override fun stop() {
            runs.end()
            reader?.let { waitUninterrupted(JOIN_MS) { left -> TimeUnit.NANOSECONDS.timedJoin(it, maxOf(left, MIN_JOIN_NS)); !it.isAlive } }
            input.stop()
        }

        override fun release() = input.release()
    }

private const val JOIN_MS = 500L

/** A join for less than 1 ms can be one for ever. */
private const val MIN_JOIN_NS = 1_000_000L

/** The runs of a camera, with one for each time that it opens. */
internal class CameraRuns {
    /**
     * One opening. Its pictures come on [executor], which is one thread of its own (gone a second after the last one):
     * a push of an earlier opening that hangs keeps none of them waiting, so they are dropped and not pushed later.
     */
    class Opening(private val run: DeviceRuns.Run?) {
        val executor: Executor = ThreadPoolExecutor(1, 1, 1, TimeUnit.SECONDS, LinkedBlockingQueue()) { Thread(it, "wisesip-camera") }
            .apply { allowCoreThreadTimeOut(true) }
        val isNewest: Boolean get() = run?.isNewest == true

        fun push(push: () -> Unit) {
            run?.push(push)
        }
    }

    private val runs = DeviceRuns()

    /** Main thread only: the run of the newest start that is known there, or of the last opening for it. */
    private var run: DeviceRuns.Run? = null

    /** A new start; what it gives is for [started], on the main thread. */
    fun begin(): DeviceRuns.Run = runs.begin()

    /** From now on no opening pushes, not even one that the main thread has still to make. */
    fun end() = runs.end()

    fun started(begun: DeviceRuns.Run) {
        run = begun
    }

    fun open(): Opening {
        run = run?.let(runs::follow)
        return Opening(run)
    }
}
