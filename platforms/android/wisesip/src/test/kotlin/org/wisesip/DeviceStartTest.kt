package org.wisesip

import java.util.concurrent.ConcurrentLinkedQueue
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference
import java.util.concurrent.locks.LockSupport
import kotlin.concurrent.thread
import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.rules.Timeout
import org.wisesip.media.AudioDriver
import org.wisesip.media.AudioPart
import org.wisesip.media.AudioSession
import org.wisesip.media.BridgeMedia
import org.wisesip.media.CameraDriver
import org.wisesip.media.CameraRuns
import org.wisesip.media.DeviceRuns
import org.wisesip.media.ModeAccess
import org.wisesip.media.Recorder
import org.wisesip.media.SharedAudioMode
import org.wisesip.media.deviceScope
import org.wisesip.media.microphonePart
import org.wisesip.media.runner

/** No device is refused a start: not while a push of its last run hangs, nor when its thread's interrupt flag is set. */
class DeviceStartTest {
    @get:Rule
    val limit: Timeout = Timeout.seconds(60)

    private val logger = java.util.logging.Logger.getLogger("WiseSip")

    @Before
    fun quiet() {
        logger.useParentHandlers = false
    }

    @After
    fun loud() {
        logger.useParentHandlers = true
    }

    private fun awaitTrue(what: String, condition: () -> Boolean) {
        val until = System.nanoTime() + 5_000_000_000L
        while (!condition()) {
            if (System.nanoTime() > until) throw AssertionError("timed out waiting for $what")
            Thread.sleep(2)
        }
    }

    /** What reaches the Core, each item as the number of the start (of the recorder, of the opening) that it came from. */
    private class Sink {
        val items = CopyOnWriteArrayList<Int>()
        private val hold = AtomicBoolean()
        private val release = CountDownLatch(1)

        @Volatile
        var isHeld = false
            private set

        fun push(number: Int) {
            if (hold.compareAndSet(true, false)) {
                isHeld = true
                release.await(20, TimeUnit.SECONDS)
                isHeld = false
            }
            items += number
        }

        fun holdNext() = hold.set(true)
        fun release() = release.countDown()
    }

    /** A recorder that has a piece every 2 ms until it is stopped. */
    private class Source(private val number: Int) : Recorder {
        @Volatile
        var runs = false

        @Volatile
        var inRead = false

        @Volatile
        var stoppedInRead = false
        override fun start() {
            runs = true
        }
        override fun read(piece: ShortArray): Int {
            inRead = true
            LockSupport.parkNanos(2_000_000)
            piece[0] = number.toShort()
            inRead = false
            return if (runs) piece.size else 0
        }
        override fun stop() {
            stoppedInRead = inRead
            runs = false
        }
        override fun release() = Unit
    }

    /** The real session, switch and microphone part, on sources that a test makes. */
    private class Audio(private val sink: Sink) : AudioDriver {
        val sources = CopyOnWriteArrayList<Source>()
        private val runs = DeviceRuns()
        private val speaker = object : AudioPart {
            override fun start() = Unit
            override fun stop() = Unit
            override fun release() = Unit
        }
        private val session = AudioSession(
            SharedAudioMode(3), object : ModeAccess { override var mode = 0 }, { speaker },
            { microphonePart(Source(sources.size + 1).also { sources += it }, 1, runs) { sink.push(it[0].toInt()) } },
        )

        override fun start(microphone: Boolean) = session.start(microphone)
        override fun stop() = session.stop()
        override fun play(samples: ShortArray, sampleRate: Int) = Unit
    }

    /** The real runs, as CameraCapture uses them, with a main thread and openings that give the newest picture each 2 ms. */
    private class Camera(private val sink: Sink) : CameraDriver {
        val openings = AtomicInteger()
        private val runs = CameraRuns()
        private val main = Executors.newSingleThreadExecutor { Thread(it, "main").apply { isDaemon = true } }
        private var open: AtomicBoolean? = null

        override fun start(): Boolean {
            val begun = runs.begin()
            main.execute {
                runs.started(begun)
                openCamera()
            }
            return true
        }

        override fun stop() {
            runs.end()
            main.execute { open?.set(false) }
        }

        override fun reclaim() = Unit

        override fun setFacing(facing: CameraFacing) = main.execute { openCamera() }

        private fun openCamera() {
            open?.set(false)
            val isOpen = AtomicBoolean(true)
            open = isOpen
            val opening = runs.open()
            val number = openings.incrementAndGet()
            thread(isDaemon = true) {
                val analysed = AtomicBoolean(true)
                while (isOpen.get()) {
                    if (analysed.compareAndSet(true, false)) {
                        opening.executor.execute {
                            if (opening.isNewest) opening.push { sink.push(number) }
                            analysed.set(true)
                        }
                    }
                    LockSupport.parkNanos(2_000_000)
                }
            }
        }
    }

    private class Rig {
        val sound = Sink()
        val pictures = Sink()
        val audio = Audio(sound)
        val camera = Camera(pictures)
        val media = BridgeMedia(MediaOptions.Automatic, audio, camera, deviceScope(Dispatchers.Default).runner()) { true }

        fun calls(count: Int, new: Boolean = false) {
            if (new) media.request(audio = true, camera = true)
            runBlocking { withTimeout(5_000) { media.refresh({ count > 0 }) { count }.forEach { it.await() } } }
        }
    }

    @Test
    fun aDeviceStartsWhileAPushOfItsLastRunHangsAndGivesWhatItHasOnceThatHasReturned() {
        for (overlapping in listOf(false, true)) {
            val rig = Rig()
            val sinks = listOf(rig.sound, rig.pictures)
            rig.calls(1, new = true)
            awaitTrue("sound and pictures of call 1") { sinks.all { it.items.size > 5 } }
            sinks.forEach { it.holdNext() }
            awaitTrue("the pushes to hang") { sinks.all { it.isHeld } }
            val before = sinks.map { it.items.size }
            rig.calls(0)
            val from = System.nanoTime()
            rig.calls(1, new = true)
            val took = (System.nanoTime() - from) / 1_000_000
            awaitTrue("both to be open (${rig.audio.sources.size}, ${rig.camera.openings})") {
                rig.audio.sources.lastOrNull()?.runs == true && rig.audio.sources.size == 2 && rig.camera.openings.get() == 2
            }
            assertTrue("the start took $took ms, with the pushes held: ${sinks.map { it.isHeld }}", took < 250 && sinks.all { it.isHeld })
            if (overlapping) rig.calls(2, new = true)
            Thread.sleep(2_000)
            if (overlapping) rig.calls(1)
            assertEquals("nothing goes beside the one that hangs", before, sinks.map { it.items.size })
            sinks.forEach { it.release() }
            awaitTrue("sound and pictures of the next call: ${sinks.map { it.items.takeLast(3) }}") { sinks.all { s -> s.items.count { it == 2 } > 20 } }
            for (sink in sinks) {
                val after = sink.items.drop(before[sinks.indexOf(sink)])
                assertEquals("the one that hung, and then only the new run's", listOf(1) + List(after.size - 1) { 2 }, after)
            }
            assertEquals("opened once for the next call", 2 to 2, rig.audio.sources.size to rig.camera.openings.get())
            rig.calls(0)
        }
    }

    @Test
    fun aCameraThatOpensAgainInARunWhileAPushHangsGivesItsPicturesOnceThatHasReturned() {
        val rig = Rig()
        rig.calls(1, new = true)
        awaitTrue("pictures") { rig.pictures.items.size > 5 }
        rig.pictures.holdNext()
        awaitTrue("the push to hang") { rig.pictures.isHeld }
        val before = rig.pictures.items.size
        rig.camera.setFacing(CameraFacing.Back)
        awaitTrue("the other camera") { rig.camera.openings.get() == 2 }
        Thread.sleep(200)
        assertEquals(before, rig.pictures.items.size)
        rig.pictures.release()
        awaitTrue("its pictures") { rig.pictures.items.count { it == 2 } > 20 }
        val after = rig.pictures.items.drop(before)
        assertEquals(listOf(1) + List(after.size - 1) { 2 }, after)
        rig.calls(0)
    }

    /** A push that hangs holds up only its own opening's thread: the next one's pictures come, and are dropped, not kept. */
    @Test
    fun thePicturesOfANewOpeningAreDroppedAndNotKeptWhileAnOldPushHangs() {
        val runs = CameraRuns()
        runs.started(runs.begin())
        val old = runs.open()
        val inside = CountDownLatch(1)
        val release = CountDownLatch(1)
        old.executor.execute {
            old.push {
                inside.countDown()
                release.await(20, TimeUnit.SECONDS)
            }
        }
        assertTrue(inside.await(5, TimeUnit.SECONDS))
        runs.end()
        runs.started(runs.begin())
        val new = runs.open()
        val came = CountDownLatch(20)
        val pushed = AtomicInteger()
        repeat(20) {
            new.executor.execute {
                new.push { pushed.incrementAndGet() }
                came.countDown()
            }
        }
        val all = came.await(2, TimeUnit.SECONDS)
        release.countDown()
        assertTrue("${came.count} pictures waited for the push of the last run", all)
        awaitTrue("a picture after it") {
            new.executor.execute { new.push { pushed.addAndGet(100) } }
            pushed.get() >= 100
        }
        assertEquals("those that came while it hung", 0, pushed.get() % 100)
    }

    @Test
    fun eachOpeningOfACameraHasARunOfItsOwnAndNoneIsForAStartThatHasEnded() {
        val runs = CameraRuns()
        fun pushes(opening: CameraRuns.Opening): Boolean {
            var did = false
            opening.push { did = true }
            assertEquals(did, opening.isNewest)
            return did
        }
        assertEquals("nothing has started", false, pushes(runs.open()))
        runs.started(runs.begin())
        val first = runs.open()
        assertEquals(true, pushes(first))
        val turned = runs.open()
        assertEquals("the one before, and the one that is open", listOf(false, true), listOf(first, turned).map(::pushes))
        runs.end()
        assertEquals("opened late for a start that has ended", listOf(false, false), listOf(turned, runs.open()).map(::pushes))
    }

    /** One thread, which the app's jobs and the SDK's share, as they do that of Dispatchers.IO. It takes no flag away. */
    private class OneThread : CoroutineDispatcher(), AutoCloseable {
        private val queue = ConcurrentLinkedQueue<Runnable>()
        private val over = AtomicBoolean()
        val thread = thread(isDaemon = true) {
            while (!over.get()) queue.poll()?.run() ?: LockSupport.parkNanos(100_000)
        }

        override fun dispatch(context: CoroutineContext, block: Runnable) {
            queue += block
        }

        fun <T> call(body: () -> T): T {
            val result = AtomicReference<Result<T>>()
            queue += Runnable { result.set(runCatching(body)) }
            while (result.get() == null) Thread.sleep(1)
            return result.get().getOrThrow()
        }

        override fun close() = over.set(true)
    }

    @Test
    fun anInterruptFlagThatAJobLeftIsNotSeenByADevicePassNorByTheJobAfterIt() {
        OneThread().use { shared ->
            val run = deviceScope(shared).runner()
            val seen = CopyOnWriteArrayList<Boolean>()
            val device = DeviceRuns()
            for (duringThePass in listOf(false, true)) {
                shared.call { if (!duringThePass) Thread.currentThread().interrupt() }
                val done = CountDownLatch(1)
                run {
                    seen += Thread.currentThread().isInterrupted
                    if (duringThePass) Thread.currentThread().interrupt()
                    seen += !device.begin().isNewest
                    done.countDown()
                }
                assertTrue(done.await(5, TimeUnit.SECONDS))
                seen += shared.call { Thread.interrupted() }
            }
            // The job that asks for the pass is on the same thread, and is over when the pass runs there.
            val done = CountDownLatch(1)
            shared.call {
                run {
                    seen += Thread.currentThread() !== shared.thread
                    seen += Thread.currentThread().isInterrupted
                    done.countDown()
                }
                Thread.currentThread().interrupt()
            }
            assertTrue(done.await(5, TimeUnit.SECONDS))
            seen += shared.call { Thread.interrupted() }
            assertEquals("the flag in the pass, refused, the flag after it; twice, and on the asking job's thread", List(9) { false }, seen.toList())
        }
    }

    /** When the SDK's scope takes no more work, a pass runs on the app's thread, whose flag is the app's. */
    @Test
    fun aDevicePassOnTheAppsOwnThreadDoesNotSeeItsFlagAndGivesItBack() {
        val over = object : CoroutineDispatcher() {
            override fun dispatch(context: CoroutineContext, block: Runnable) = throw java.util.concurrent.RejectedExecutionException()
        }
        val unconfined = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        for ((name, scope) in mapOf("refused" to deviceScope(over), "unconfined" to unconfined)) {
            val seen = CopyOnWriteArrayList<Any>()
            thread {
                val mine = Thread.currentThread()
                for (flag in listOf(true, false)) {
                    if (flag) mine.interrupt()
                    scope.runner()() {
                        seen += Thread.currentThread() === mine
                        seen += Thread.currentThread().isInterrupted
                    }
                    seen += Thread.interrupted()
                }
                // One that comes in the pass is the app's too.
                scope.runner()() { mine.interrupt() }
                seen += Thread.interrupted()
            }.join()
            assertEquals("$name: on this thread, the flag in it and after it", listOf(true, false, true, true, false, false, true), seen.toList<Any>())
        }
    }

    @Test
    fun theMicrophoneOpensOnAThreadOfDispatchersIoThatAJobOfTheAppLeftInterrupted() {
        val app = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        val rounds = 200
        val withMicrophone = AtomicInteger()
        val sameThread = AtomicInteger()
        repeat(rounds) {
            val sink = Sink()
            val audio = Audio(sink)
            val run = deviceScope(Dispatchers.Default).runner()
            val opened = CountDownLatch(1)
            app.launch {
                val mine = Thread.currentThread()
                run {
                    if (Thread.currentThread() === mine) sameThread.incrementAndGet()
                    if (audio.start(true)) withMicrophone.incrementAndGet()
                    audio.stop()
                    opened.countDown()
                }
                mine.interrupt()
            }
            assertTrue(opened.await(5, TimeUnit.SECONDS))
        }
        app.cancel()
        println("INTERRUPTED rounds=$rounds onTheSameThread=$sameThread")
        assertTrue("nothing was shared", sameThread.get() > rounds / 4)
        assertEquals(rounds, withMicrophone.get())
    }

    @Test
    fun aStopWaitsForTheReaderAlsoWhenItsThreadIsInterruptedAndKeepsTheFlag() {
        for (when_ in listOf("before", "during")) {
            val inRead = CountDownLatch(1)
            val ended = AtomicBoolean()
            val stoppedEarly = AtomicBoolean()
            val source = object : Recorder {
                override fun start() = Unit
                override fun read(piece: ShortArray): Int {
                    inRead.countDown()
                    Thread.sleep(200)
                    ended.set(true)
                    return 0
                }
                override fun stop() = stoppedEarly.set(!ended.get())
                override fun release() = Unit
            }
            val part = microphonePart(source, 1, DeviceRuns()) {}
            part.start()
            assertTrue(inRead.await(5, TimeUnit.SECONDS))
            val flag = AtomicBoolean()
            val stopping = thread {
                if (when_ == "before") Thread.currentThread().interrupt()
                part.stop()
                flag.set(Thread.currentThread().isInterrupted)
            }
            if (when_ == "during") {
                Thread.sleep(50)
                stopping.interrupt()
            }
            stopping.join()
            assertEquals("interrupted $when_ the stop: the recorder stopped in its reader's read, the flag", false to true, stoppedEarly.get() to flag.get())
        }
    }

    @Test
    fun theTriesToPutTheModeBackAreSpreadAlsoWhenTheirThreadIsInterruptedAndKeepTheFlag() {
        val mode = object : ModeAccess {
            var failsUntil = Long.MAX_VALUE
            var current = 0
            override var mode: Int
                get() = current
                set(value) {
                    if (value == 0 && System.nanoTime() < failsUntil) throw SecurityException("the mode")
                    current = value
                }
        }
        val use = SharedAudioMode(3).enter(mode)
        assertEquals(3, mode.current)
        // The first four tries are over after 140 ms, the last comes after 300.
        mode.failsUntil = System.nanoTime() + 220_000_000L
        val flag = AtomicBoolean()
        thread {
            Thread.currentThread().interrupt()
            use.leave()
            flag.set(Thread.currentThread().isInterrupted)
        }.join()
        assertEquals("the mode, and the flag after it", 0 to true, mode.current to flag.get())
    }

    /** The audio opens after the interrupt has ended the pause, and before the pausing thread has the lock again. */
    @Test
    fun anAudioThatOpensAsAPauseIsInterruptedHasItsModeAtOnce() {
        val failed = CountDownLatch(4) // the pause after the fourth try is the longest: 160 ms
        val access = object : ModeAccess {
            @Volatile
            var current = 0
            override var mode: Int
                get() = current
                set(value) {
                    current = value // a write that fails can have changed the mode
                    if (value == 0 && failed.count > 0) {
                        failed.countDown()
                        throw SecurityException("the mode")
                    }
                }
        }
        val shared = SharedAudioMode(3)
        val lock = SharedAudioMode::class.java.getDeclaredField("lock").apply { isAccessible = true }
            .get(shared) as java.util.concurrent.locks.ReentrantLock
        val first = shared.enter(access)
        val closing = thread(isDaemon = true) { first.leave() }
        assertTrue(failed.await(5, TimeUnit.SECONDS))
        awaitTrue("the pause") { closing.state == Thread.State.TIMED_WAITING }
        lock.lock()
        val second = try {
            closing.interrupt()
            awaitTrue("the pause to end") { lock.hasQueuedThread(closing) }
            shared.enter(access)
        } finally {
            lock.unlock()
        }
        val from = System.nanoTime()
        awaitTrue("the mode") { access.current == 3 }
        val took = (System.nanoTime() - from) / 1_000_000
        closing.join(5_000)
        second.leave()
        assertEquals(0, access.current)
        assertTrue("the mode came after $took ms", took < 60)
    }
}
