package org.wisesip.media

import java.nio.ByteBuffer
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference
import java.util.concurrent.locks.ReentrantLock
import org.wisesip.PixelFormat

/**
 * The one order of the pictures that the SDK gets from its cameras and of what lets a phone's pictures go on. Each takes
 * a number: a picture as the camera's callback delivers it, before anything that can wait; a phone before its pictures
 * go on ([org.wisesip.Phone.beforePictures]). A picture is checked against that just before it is pushed, with no lock,
 * so the one whose push follows its check already can still go out. The microphone needs no numbers: the Core drops
 * what it was given before a command (R18), and the one piece in the SDK's hands may go out.
 */
internal object PieceOrder {
    private val last = AtomicLong()

    fun next(): Long = last.incrementAndGet()
}

/** Takes the pictures of a camera. */
internal fun interface PictureSink {
    /** [got] is when the SDK got the picture ([PieceOrder]); the rest is as [org.wisesip.Phone.pushVideo] has it. */
    @Suppress("LongParameterList")
    fun take(
        got: Long, format: PixelFormat, width: Int, height: Int, rotation: Int, planes: List<ByteBuffer>, strides: List<Int>,
    )

    /** A picture that the SDK gets with this call. */
    @Suppress("LongParameterList")
    operator fun invoke(
        format: PixelFormat, width: Int, height: Int, rotation: Int, planes: List<ByteBuffer>, strides: List<Int>,
    ) = take(PieceOrder.next(), format, width, height, rotation, planes, strides)
}

/**
 * The runs of one device. Each has a [Run] of its own to push what it gets. Once another has begun, or the run has
 * ended, it begins no push any more, however late the device's callback or reader comes back. A device is never refused
 * a run, and nothing here waits: while a push that an earlier run had begun goes on, what the new one gets is dropped.
 * So the new run's pushes start under the lock, with its first item after that push has returned, and nothing of an
 * earlier run comes after it.
 */
internal class DeviceRuns(
    /** For tests: runs in a push between its first check and its try for the lock. */
    private val beforeLock: () -> Unit = {},
) {
    /** Held during each push. Only ever tried, so a push that hangs holds up nobody, and no interrupt matters. */
    private val lock = ReentrantLock()
    private val newest = AtomicReference<Run?>()

    inner class Run {
        val isNewest: Boolean get() = newest.get() === this

        /** Runs [push], if this run is the newest and no other push runs; else the item is dropped. */
        fun push(push: () -> Unit) {
            if (!isNewest) return
            beforeLock()
            if (!lock.tryLock()) return
            try {
                if (isNewest) push()
            } finally {
                lock.unlock()
            }
        }
    }

    /** A new run, also while a push of an earlier one hangs. */
    fun begin(): Run = Run().also(newest::set)

    /** A new run in the place of [run], as [begin]; or one that never pushes, if [run] has ended or another has begun. */
    fun follow(run: Run): Run = Run().also { newest.compareAndSet(run, it) }

    /** A push that has begun goes on. */
    fun end() = newest.set(null)
}

/** The reader of one run of a microphone: gives [push] each whole piece of [size] that [read] gives, until [run] is over. */
internal fun readPieces(size: Int, read: (ShortArray) -> Int, run: DeviceRuns.Run, push: (ShortArray) -> Unit) {
    val piece = ShortArray(size)
    while (run.isNewest) {
        val count = read(piece)
        if (count <= 0) break
        if (count == size) run.push { push(piece) }
    }
}
