package org.wisesip

import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import kotlin.concurrent.thread
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.wisesip.media.AudioDriver
import org.wisesip.media.AudioPart
import org.wisesip.media.AudioSession
import org.wisesip.media.MediaController
import org.wisesip.media.ModeAccess
import org.wisesip.media.SharedAudioMode

/** The audio mode that all phones share: [AudioSession], which AudioIo runs, on parts and a mode that a test makes. */
class AudioSessionTest {
    private companion object {
        const val NORMAL = 0
        const val IN_CALL = 3
    }

    /** So that a mode that is written for ever fails its test. */
    @get:org.junit.Rule
    val limit: org.junit.rules.Timeout = org.junit.rules.Timeout.seconds(60)

    private val logger = java.util.logging.Logger.getLogger("WiseSip")

    /** What fails on purpose here is not for the test's output. */
    @org.junit.Before
    fun quiet() {
        logger.useParentHandlers = false
    }

    @org.junit.After
    fun loud() {
        logger.useParentHandlers = true
    }

    private fun within(body: suspend CoroutineScope.() -> Unit) = runBlocking(Dispatchers.Default) { withTimeout(30_000, body) }

    private suspend fun awaitTrue(what: String, condition: () -> Boolean) {
        val until = System.nanoTime() + 5_000_000_000L
        while (!condition()) {
            if (System.nanoTime() > until) throw AssertionError("timed out waiting for $what")
            delay(2)
        }
    }

    /** The device that all audio of the process shares. */
    private class Device(first: Int = NORMAL) : ModeAccess {
        val shared = SharedAudioMode(IN_CALL)
        val set = CopyOnWriteArrayList<Int>()

        /** Runs inside each write of the mode, with the new one. */
        @Volatile
        var onSet: (Int) -> Unit = {}

        @Volatile
        private var current = first

        override var mode: Int
            get() = current
            set(value) {
                onSet(value)
                current = value
                set += value
            }

        fun force(mode: Int) {
            current = mode
        }
    }

    /** What the parts of one audio do at each step, by "speaker start", "microphone release" and so on. */
    private class Parts(val steps: MutableMap<String, () -> Unit> = HashMap()) {
        val log = CopyOnWriteArrayList<String>()

        fun make(name: String): AudioPart {
            step("$name build")
            return object : AudioPart {
                override fun start() = step("$name start")
                override fun stop() = step("$name stop")
                override fun release() = step("$name release")
            }
        }

        private fun step(what: String) {
            log += what
            steps[what]?.invoke()
        }
    }

    private fun session(device: Device, parts: Parts = Parts()) =
        AudioSession(device.shared, device, { parts.make("speaker") }, { parts.make("microphone") })

    private class Driver(private val session: AudioSession) : AudioDriver {
        val running = AtomicInteger()
        override fun start(microphone: Boolean) = session.start(microphone).also { running.set(1) }
        override fun stop() = session.stop().also { running.set(2) }
        override fun play(samples: ShortArray, sampleRate: Int) = Unit
    }

    /** A phone or an Accounts with one active call on [driver]. */
    private class User(val close: () -> Unit, val stop: suspend () -> Unit)

    private fun user(shared: Boolean, driver: Driver): User {
        val core = FakeCore().also { it.phoneKey = 100L }
        val call = snapshot(id = 1, state = CallState.Active, answered = true)
        if (shared) {
            val accounts = Accounts(
                MediaOptions.Automatic, null, FakeBridgeCore(), { _, _ -> core }, Dispatchers.Default,
                audio = { driver }, hasPermission = { true },
            )
            accounts.add(Account("2001", "pw", "test"))
            core.send(call)
            return User(accounts::close) { accounts.stop() }
        }
        val phone = Phone(
            MediaOptions.Automatic, null, core, Dispatchers.Default,
            devices = { run -> MediaController(MediaOptions.Automatic, driver, null, { true }, run) },
        )
        core.send(call)
        return User(phone::close) { phone.stop() }
    }

    @Test
    fun theNextCallKeepsItsModeAndTheLastOnePutsTheFirstOnesBackHoweverSlowTheClosesAre() {
        for (first in listOf(false, true)) for (second in listOf(false, true)) {
            for (closeMs in listOf(0L, 50L, 400L)) for (gap in listOf(0L, 20L, 200L)) {
                within {
                    val name = "Accounts: $first then $second, close $closeMs ms, next call after $gap ms"
                    val device = Device()
                    val slow = Driver(session(device, Parts(hashMapOf("microphone stop" to { Thread.sleep(closeMs) }))))
                    val one = user(first, slow)
                    awaitTrue("the first call's audio") { slow.running.get() == 1 }
                    one.close()
                    delay(gap)
                    val next = Driver(session(device))
                    val two = user(second, next)
                    awaitTrue("the second call's audio") { next.running.get() == 1 }
                    awaitTrue("the first one's close") { slow.running.get() == 2 }
                    delay(10)
                    assertEquals("$name: during the second call (${device.set})", IN_CALL, device.mode)
                    two.stop()
                    awaitTrue("the second one's close") { next.running.get() == 2 }
                    delay(10)
                    assertEquals("$name: after both (${device.set})", NORMAL, device.mode)
                    one.stop()
                }
            }
        }
    }

    @Test
    fun theFirstOpenSavesTheModeAndTheLastCloseRestoresItInWhateverOrderTheyClose() {
        for (found in listOf(NORMAL, 1, IN_CALL)) {
            for (order in listOf(listOf(0, 1, 2), listOf(2, 1, 0), listOf(1, 2, 0))) {
                val device = Device(found)
                val sessions = List(3) { session(device) }
                sessions.forEach { assertTrue(it.start(true)) }
                for ((n, which) in order.withIndex()) {
                    sessions[which].stop()
                    sessions[which].stop() // does nothing more
                    assertEquals("found $found, closed ${order.take(n + 1)}", if (n == 2) found else IN_CALL, device.mode)
                }
                // And again, with another mode found.
                device.mode = 2
                sessions[0].start(false)
                sessions[0].stop()
                assertEquals(2, device.mode)
            }
        }
    }

    @Test
    fun everyStepThatThrowsLeavesTheOthersDoneAndTheModeRight() {
        val steps = listOf("build", "start", "stop", "release").flatMap { listOf("speaker $it", "microphone $it") }
        for (bad in steps) {
            val device = Device()
            val other = session(device)
            other.start(true)
            val parts = Parts(hashMapOf(bad to { throw IllegalStateException(bad) }))
            val session = session(device, parts)
            val threw = runCatching { session.start(true) }.isFailure
            assertEquals(bad, bad.endsWith("build") || bad.endsWith("start"), threw)
            session.stop()
            assertEquals("$bad, another runs", IN_CALL, device.mode)
            for (part in listOf("speaker", "microphone")) {
                val built = "$part build" in parts.log && bad != "$part build"
                assertEquals("$bad: $part ${parts.log}", if (built) 1 else 0, parts.log.count { it == "$part release" })
            }
            other.stop()
            assertEquals("$bad, the last one closed", NORMAL, device.mode)
            parts.steps.clear()
            assertTrue(session.start(true))
            assertEquals(IN_CALL, device.mode)
            session.stop()
            assertEquals(NORMAL, device.mode)
        }
    }

    @Test
    fun aPartThatCannotBeHadLeavesNothingAndTheModeAlone() {
        val device = Device()
        val parts = Parts()
        val noMicrophone = AudioSession(device.shared, device, { parts.make("speaker") }, { null })
        assertTrue(!noMicrophone.start(true))
        assertEquals(listOf("speaker build", "speaker release"), parts.log.toList())
        assertTrue(noMicrophone.start(false))
        assertEquals(IN_CALL, device.mode)
        noMicrophone.stop()
        assertTrue(!AudioSession(device.shared, device, { null }, { parts.make("microphone") }).start(true))
        assertEquals(listOf(IN_CALL, NORMAL), device.set.toList())
    }

    @Test
    fun anOpenOrACloseThatHangsKeepsNoOtherAudioFromItsModeAndGivesItBackWhenItComesBack() {
        for (hanging in listOf("speaker start", "microphone start", "microphone stop", "speaker release")) {
            val device = Device()
            val inside = CountDownLatch(1)
            val release = CountDownLatch(1)
            val stuck = session(device, Parts(hashMapOf(hanging to { inside.countDown(); release.await(10, TimeUnit.SECONDS); Unit })))
            val hung = thread(isDaemon = true) {
                stuck.start(true)
                stuck.stop()
            }
            assertTrue(inside.await(5, TimeUnit.SECONDS))
            val whileOther = AtomicInteger(-1)
            val others = thread(isDaemon = true) {
                val other = session(device)
                other.start(true)
                whileOther.set(device.mode)
                other.stop()
            }
            others.join(2_000)
            val waited = others.isAlive
            val during = device.mode
            release.countDown()
            hung.join(5_000)
            assertTrue("another audio waited for the one that hangs at $hanging", !waited)
            assertEquals("$hanging: while another audio runs", IN_CALL, whileOther.get())
            assertEquals("$hanging: the one that hangs is open still", IN_CALL, during)
            assertEquals("$hanging: after all", NORMAL, device.mode)
        }
    }

    @Test
    fun aModeThatCannotBeWrittenFailsNoAudioAndIsNeverTakenForTheOneToPutBack() {
        for (failing in listOf(IN_CALL, NORMAL)) {
            val device = Device()
            val session = session(device)
            device.onSet = { if (it == failing) throw SecurityException("the mode") }
            assertTrue(session.start(true))
            session.stop()
            device.onSet = {}
            // After a failed restore the device is in a call's mode: the next one must not save that.
            assertTrue(session.start(true))
            session.stop()
            assertEquals("writing $failing failed", NORMAL, device.mode)
        }
    }

    @Test
    fun aModeThatCannotBePutBackIsTriedAgainButNotForEver() {
        for (failures in listOf(1, 2, 4, Int.MAX_VALUE)) {
            val device = Device()
            val tries = AtomicInteger()
            device.onSet = { if (it == NORMAL && tries.incrementAndGet() <= failures) throw SecurityException("the mode") }
            val session = session(device)
            session.start(true)
            val from = System.nanoTime()
            session.stop()
            val took = (System.nanoTime() - from) / 1_000_000
            assertEquals("$failures failures", if (failures > 4) IN_CALL to 5 else NORMAL to failures + 1, device.mode to tries.get())
            // A stop waits for its devices for 1 s, which includes the microphone's 500 ms.
            assertTrue("$took ms", took < 450)
            // The next audio puts back what the first one found, also after all tries have failed.
            device.onSet = {}
            session.start(true)
            session.stop()
            assertEquals("$failures failures, the next audio", NORMAL, device.mode)
        }
    }

    @Test
    fun anAudioThatOpensBetweenTwoTriesHasItsModeAtOnceAndKeepsIt() {
        // A write that fails can have changed the mode, or not; the pause after the fourth try is the longest (160 ms).
        for (changes in listOf(false, true)) {
            val device = Device()
            val failed = CountDownLatch(4)
            val isOpen = AtomicBoolean()
            val late = AtomicInteger()
            val first = session(device)
            first.start(true)
            device.onSet = { mode ->
                if (mode == NORMAL) {
                    if (isOpen.get()) late.incrementAndGet()
                    if (changes) device.force(mode)
                    failed.countDown()
                    throw SecurityException("the mode")
                }
            }
            val closing = thread(isDaemon = true) { first.stop() }
            assertTrue(failed.await(5, TimeUnit.SECONDS))
            val from = System.nanoTime()
            val second = session(device)
            second.start(true)
            isOpen.set(true)
            closing.join(5_000)
            val took = (System.nanoTime() - from) / 1_000_000
            assertTrue("the first one's stop went on with its tries for $took ms", !closing.isAlive && took < 110)
            assertEquals("a failed write changes the mode: $changes", IN_CALL, device.mode)
            Thread.sleep(300)
            assertEquals("the mode of the second audio: ${device.set}", IN_CALL, device.mode)
            assertEquals("tries after it had opened", 0, late.get())
            device.onSet = {}
            second.stop()
            assertEquals(NORMAL, device.mode)
        }
    }

    @Test
    fun theTriesAreSpreadSoThatAnAudioThatOnlyOpensAndClosesCostsNone() {
        repeat(5) { round ->
            val device = Device()
            val failed = CountDownLatch(4)
            val from = System.nanoTime()
            // Fails for 250 ms: the first four tries are over after 140, the last comes after 300.
            device.onSet = {
                if (it == NORMAL && System.nanoTime() - from < 250_000_000L) {
                    failed.countDown()
                    throw SecurityException("the mode")
                }
            }
            val first = session(device)
            first.start(true)
            val closing = thread(isDaemon = true) { first.stop() }
            assertTrue(failed.await(5, TimeUnit.SECONDS))
            Thread.sleep(20) // until it waits for the last try
            device.shared.enter(device).leave()
            closing.join(5_000)
            assertEquals("round $round: ${device.set}", NORMAL, device.mode)
        }
    }

    @Test
    fun whateverRacesAModeThatFailsFourTimesInARowIsPutBack() {
        repeat(40) { round ->
            val device = Device()
            val inARow = AtomicInteger()
            val random = java.util.Random(round.toLong())
            device.onSet = {
                if (it == NORMAL) {
                    if (inARow.get() < 4 && synchronized(random) { random.nextInt(3) } > 0) {
                        inARow.incrementAndGet()
                        throw SecurityException("the mode")
                    }
                    inARow.set(0)
                }
            }
            val threads = List(4) {
                thread(isDaemon = true) {
                    val session = session(device)
                    repeat(10) {
                        session.start(true)
                        session.stop()
                    }
                }
            }
            threads.forEach { it.join(20_000) }
            assertTrue("round $round: a thread is stuck", threads.none { it.isAlive })
            assertEquals("round $round: ${device.set.takeLast(6)}", NORMAL, device.mode)
        }
    }

    @Test
    fun aWriteOfTheModeThatHangsHoldsUpNoOtherAudio() {
        val device = Device()
        val inside = CountDownLatch(1)
        val release = CountDownLatch(1)
        val first = session(device)
        first.start(true)
        device.onSet = {
            if (it == NORMAL) {
                inside.countDown()
                release.await(10, TimeUnit.SECONDS)
            }
        }
        val closing = thread(isDaemon = true) { first.stop() }
        assertTrue(inside.await(5, TimeUnit.SECONDS))
        val second = session(device)
        val opening = thread(isDaemon = true) { second.start(true) }
        opening.join(2_000)
        val waited = opening.isAlive
        release.countDown()
        closing.join(5_000)
        opening.join(5_000)
        assertTrue("the next audio waited for the mode of the one before", !waited)
        assertEquals(IN_CALL, device.mode)
        second.stop()
        assertEquals(NORMAL, device.mode)
    }

    @Test
    fun whateverRacesTheModeIsACallsWhileAudioRunsAndTheFirstOneAfterwards() {
        repeat(200) { round ->
            val device = Device()
            val wrong = AtomicInteger()
            val kept = session(device)
            val threads = List(4) { n ->
                thread(isDaemon = true) {
                    val random = java.util.Random(round * 10L + n)
                    val session = session(device, Parts(hashMapOf("speaker stop" to { if (random.nextInt(4) == 0) throw IllegalStateException() })))
                    repeat(20) {
                        session.start(random.nextBoolean())
                        if (random.nextInt(3) == 0) Thread.yield()
                        session.stop()
                    }
                }
            }
            if (round % 2 == 0) {
                kept.start(true)
                // Once the mode has been taken it stays while this one runs.
                val until = System.nanoTime() + 1_000_000_000L
                while (device.mode != IN_CALL && System.nanoTime() < until) Thread.onSpinWait()
                threads.forEach { it.join(10_000) }
                if (device.mode != IN_CALL) wrong.incrementAndGet()
                kept.stop()
            } else {
                threads.forEach { it.join(10_000) }
            }
            assertTrue("round $round: a thread is stuck", threads.none { it.isAlive })
            assertEquals("round $round", 0, wrong.get())
            assertEquals("round $round: ${device.set.takeLast(6)}", NORMAL, device.mode)
        }
    }
}
