package org.wisesip

import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Test
import org.wisesip.media.AudioDriver
import org.wisesip.media.CameraBinder
import org.wisesip.media.CameraDriver
import org.wisesip.media.CameraPreview
import org.wisesip.media.MediaController
import org.wisesip.media.SharedCamera

/** What asks for the one camera of the process anew, from the calls and switches of the phones down to [SharedCamera]. */
class CameraRequestsTest {
    private val a = Account("2001", "pw", "test")
    private val b = Account("2003", "pw", "test")

    private class NoPreview(override val camera: CameraDriver?) : CameraPreview {
        override fun onShown(shown: Boolean) = Unit
    }

    /**
     * Where the phones handle their events and their devices open and close: on [Dispatchers.Default], but not while it
     * is paused. It counts what is to run, which counts from the moment that it is asked for.
     */
    private class Work : CoroutineDispatcher() {
        private val unfinished = AtomicInteger()
        private val waiting = ArrayList<() -> Unit>()
        private var paused = false

        val isIdle: Boolean get() = unfinished.get() == 0

        override fun dispatch(context: CoroutineContext, block: Runnable) {
            unfinished.incrementAndGet()
            val start = {
                Dispatchers.Default.dispatch(context) {
                    try {
                        block.run()
                    } finally {
                        unfinished.decrementAndGet()
                    }
                }
            }
            val later = synchronized(waiting) { paused.also { if (it) waiting += start } }
            if (!later) start()
        }

        fun pause() = synchronized(waiting) { paused = true }

        fun goOn() = synchronized(waiting) { paused = false; waiting.toList().also { waiting.clear() } }.forEach { it() }
    }

    /** The process's camera, with its main thread. */
    private class Process : CameraBinder<CameraDriver, NoPreview> {
        val main = Executors.newSingleThreadExecutor { Thread(it, "main").apply { isDaemon = true } }
        val shared = SharedCamera(this)

        @Volatile
        var holder: String? = null

        override fun whenReady(capture: CameraDriver, then: () -> Unit) = then()
        override fun open(capture: CameraDriver): Boolean {
            holder = capture.toString()
            return true
        }
        override fun closeAll() {
            holder = null
        }
        override fun show(preview: NoPreview) = true
        override fun hide(preview: NoPreview) = Unit

        /** Like CameraCapture: each call is for the main thread. */
        fun driver(name: String) = object : CameraDriver {
            override fun start(): Boolean {
                main.execute { shared.start(this) }
                return true
            }
            override fun stop() = main.execute { shared.stop(this) }
            override fun reclaim() = main.execute { shared.start(this) }
            override fun setFacing(facing: CameraFacing) = main.execute { shared.turned(this) }
            override fun toString() = name
        }

    }

    private object NoAudio : AudioDriver {
        override fun start(microphone: Boolean) = true
        override fun stop() = Unit
        override fun play(samples: ShortArray, sampleRate: Int) = Unit
    }

    private val process = Process()
    private val work = Work()
    private val phones = ArrayList<Phone>()

    /**
     * Who has the camera once everything that was asked for is done: the phones' events, their requests, the devices'
     * passes and then what those gave the main thread, which asks for nothing itself.
     */
    private fun Process.settled(): String? {
        val until = System.nanoTime() + 10_000_000_000L
        while (!work.isIdle) {
            if (System.nanoTime() > until) throw AssertionError("the phones are never done")
            Thread.sleep(1)
        }
        main.submit { }.get(5, TimeUnit.SECONDS)
        return holder
    }

    @After
    fun end() {
        phones.forEach { it.close() }
        process.settled()
        process.main.shutdown()
    }

    private fun within(body: suspend CoroutineScope.() -> Unit) = runBlocking(Dispatchers.Default) { withTimeout(50_000, body) }

    private suspend fun awaitTrue(what: String, condition: () -> Boolean) {
        val until = System.nanoTime() + 3_000_000_000L
        while (!condition()) {
            if (System.nanoTime() > until) throw AssertionError("timed out waiting for $what")
            delay(1)
        }
    }

    private class Line(val core: FakeCore, val phone: Phone) {
        fun send(id: Long, state: CallState = CallState.Active, video: Boolean = true, held: Boolean = false) =
            core.send(snapshot(id = id, state = state, video = video, held = held, answered = true))

        fun end(id: Long) = send(id, CallState.Ended(end(CallEndKind.RemoteHangup)))
    }

    private suspend fun Line.up(id: Long, video: Boolean = true) {
        send(id, video = video)
        awaitTrue("call $id") { phone.calls.value.any { it.id == id && it.state.value == CallState.Active } }
    }

    private suspend fun Line.down(id: Long) {
        end(id)
        awaitTrue("the end of call $id") { phone.calls.value.none { it.id == id } }
    }

    private fun plain(name: String): Line {
        val core = FakeCore()
        val phone = Phone(
            MediaOptions.Automatic, null, core, work,
            devices = { run -> MediaController(MediaOptions.Automatic, NoAudio, process.driver(name), { true }, run) },
        )
        phones += phone
        return Line(core, phone)
    }

    private class Shared(val accounts: Accounts, val a: Line, val b: Line)

    private fun shared(): Shared {
        val cores = HashMap<Account, FakeCore>()
        val accounts = Accounts(
            MediaOptions.Automatic, null, FakeBridgeCore(),
            { account, _ -> FakeCore().also { it.phoneKey = if (account == a) 100L else 101L; cores[account] = it } },
            work, audio = { NoAudio }, hasPermission = { true }, camera = { process.driver("accounts") },
        )
        val (first, second) = listOf(a, b).map { Line(cores.apply { accounts.add(it) }.getValue(it), accounts.phones.value.last()) }
        return Shared(accounts, first, second)
    }

    /** Another phone takes the camera, after all that was asked for before, and its call ends, which must not give it back. */
    private suspend fun lose() {
        process.settled()
        val other = plain("other")
        other.up(1)
        assertEquals("other", process.settled())
        other.down(1)
        assertEquals("the other phone has only stopped", null, process.settled())
    }

    @Test
    fun aPlainPhonesSwitchOffAndOnTakesTheCameraAgainHoweverQuickItIs() = within {
        for (pause in listOf(0L, 0L, 0L, 0L, 0L, 0L, 0L, 0L, 1L, 100L)) {
            val line = plain("phone")
            line.up(1)
            lose()
            line.phone.isCameraEnabled = false
            if (pause > 0) delay(pause)
            line.phone.isCameraEnabled = true
            assertEquals("on again after $pause ms", "phone", process.settled())
            line.down(1)
            assertEquals(null, process.settled())
        }
    }

    @Test
    fun onlyANewVideoCallASwitchOnOrATurnTakesAPlainPhonesCameraAgain() = within {
        val steps = mapOf<String, suspend (Line) -> Unit>(
            "+ the next call, at once" to { it.end(1); it.send(2) },
            "+ a second call" to { it.up(2) },
            "+ video is added again" to { it.send(1, video = false); it.send(1) },
            "+ the other camera" to { it.phone.cameraFacing = CameraFacing.Back },
            "- hold and resume" to { it.send(1, held = true); it.send(1) },
            "- a second call without video" to { it.up(2, video = false) },
            "- on, which it was" to { it.phone.isCameraEnabled = true },
            "- off" to { it.phone.isCameraEnabled = false },
        )
        for ((step, act) in steps) {
            val line = plain("phone")
            line.up(1)
            lose()
            act(line)
            assertEquals(step, if (step.startsWith("+")) "phone" else null, process.settled())
            line.phone.close()
            assertEquals(step, null, process.settled())
        }
    }

    @Test
    fun onlyANewVideoCallOrASwitchOnTakesTheCameraOfAccountsAgainWhileAnotherAccountWantsIt() = within {
        val steps = mapOf<String, suspend (Shared) -> Unit>(
            "+ off and on" to { it.a.phone.isCameraEnabled = false; it.a.phone.isCameraEnabled = true },
            "+ off, and on later" to { it.a.phone.isCameraEnabled = false; delay(100); it.a.phone.isCameraEnabled = true },
            "+ the next call, at once" to { it.a.end(1); it.a.send(2) },
            "+ the next call, later" to { it.a.down(1); delay(100); it.a.up(2) },
            "+ video is added again" to { it.a.send(1, video = false); it.a.send(1) },
            "+ a call with its camera off, then on" to {
                it.a.down(1)
                it.a.phone.isCameraEnabled = false
                it.a.up(2)
                assertEquals("a call with its camera off", null, process.settled())
                it.a.phone.isCameraEnabled = true
            },
            "- hold and resume" to { it.a.send(1, held = true); it.a.send(1) },
            "- a removal of the other" to { it.accounts.remove(a) },
            "- the end of the other call" to { it.a.down(1) },
            "- a hang-up of the other call" to { it.a.phone.calls.value.single().hangUp() },
            "- off on the other" to { it.a.phone.isCameraEnabled = false },
            "- the other camera" to { it.a.phone.cameraFacing = CameraFacing.Back },
            "- a call without video" to { it.a.down(1); it.a.up(2, video = false) },
            "- off and on without a call" to { it.a.down(1); it.a.phone.isCameraEnabled = false; it.a.phone.isCameraEnabled = true },
            "- off and on of a phone that was removed" to {
                it.accounts.remove(a)
                it.a.phone.isCameraEnabled = false
                it.a.phone.isCameraEnabled = true
            },
        )
        for ((step, act) in steps) {
            val shared = shared()
            shared.a.up(1)
            shared.b.up(1)
            lose()
            act(shared)
            assertEquals(step, if (step.startsWith("+")) "accounts" else null, process.settled())
            shared.accounts.stop()
            assertEquals(step, null, process.settled())
        }
    }

    @Test
    fun aPhoneWhoseRemovalHasBegunAsksForNothingAlsoBeforeItsStopRuns() = within {
        val shared = shared()
        shared.a.up(1)
        shared.b.up(1)
        lose()
        work.pause()
        val removal = launch { shared.accounts.remove(a) }
        awaitTrue("the removal") { shared.accounts.list.value == listOf(b) }
        shared.a.phone.isCameraEnabled = false
        shared.a.phone.isCameraEnabled = true
        work.goOn()
        removal.join()
        assertEquals(null, process.settled())
        shared.accounts.stop()
    }

    @Test
    fun whoeverIsAskedForLastHasTheCameraAndAnEndGivesItToNobody() = within {
        val shared = shared()
        val line = plain("phone")
        shared.a.up(1)
        shared.b.up(1)
        assertEquals("accounts", process.settled())
        line.up(1)
        assertEquals("phone", process.settled())
        shared.a.phone.isCameraEnabled = false
        shared.a.phone.isCameraEnabled = true
        assertEquals("accounts", process.settled())
        line.phone.isCameraEnabled = false
        line.phone.isCameraEnabled = true
        assertEquals("phone", process.settled())
        shared.b.down(1)
        assertEquals("the end of a call of another", "phone", process.settled())
        shared.b.up(2)
        assertEquals("a new call", "accounts", process.settled())
        line.down(1)
        assertEquals("the phone that had lost it ends", "accounts", process.settled())
        line.up(2)
        assertEquals("phone", process.settled())
        line.down(2)
        assertEquals("nobody asked", null, process.settled())
        shared.accounts.stop()
    }
}
