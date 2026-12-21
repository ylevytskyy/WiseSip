package org.wisesip

import java.nio.ByteBuffer
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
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
import org.wisesip.internal.BridgeCore
import org.wisesip.internal.CoreBridge
import org.wisesip.media.AudioDriver
import org.wisesip.media.MediaController
import org.wisesip.media.PictureSink
import org.wisesip.media.PieceOrder

/** No command waits for a push of sound or of a picture, and none drops what is in hand for another listener (R18). */
class PushWaitTest {
    private val a = Account("2001", "pw", "test")
    private val b = Account("2003", "pw", "test")

    private fun within(body: suspend CoroutineScope.() -> Unit) = runBlocking(Dispatchers.Default) { withTimeout(60_000, body) }

    private suspend fun awaitTrue(what: String, condition: () -> Boolean) {
        val until = System.nanoTime() + 3_000_000_000L
        while (!condition()) {
            if (System.nanoTime() > until) throw AssertionError("timed out waiting for $what")
            delay(1)
        }
    }

    private object NoAudio : AudioDriver {
        override fun start(microphone: Boolean) = true
        override fun stop() = Unit
        override fun play(samples: ShortArray, sampleRate: Int) = Unit
    }

    /** Pushes of sound and pictures stay in here, once each, while it is closed. */
    private class Held {
        private val inside = CountDownLatch(2)
        private val release = CountDownLatch(1)
        private val entered = AtomicInteger()

        fun push() {
            if (entered.incrementAndGet() > 2) return
            inside.countDown()
            release.await(30, TimeUnit.SECONDS)
        }

        fun bothInside() = inside.await(5, TimeUnit.SECONDS) && release.count == 1L
        fun open() = release.countDown()
    }

    private class Core(val inner: FakeCore, private val onPush: () -> Unit) : CoreBridge by inner {
        val pictures = CopyOnWriteArrayList<Int>()

        override fun pushAudio(samples: ShortArray, frames: Int, sampleRate: Int, channels: Int) = onPush()

        override fun pushVideo(
            format: Int, width: Int, height: Int, rotation: Int,
            plane0: ByteBuffer, stride0: Int, plane1: ByteBuffer?, stride1: Int, plane2: ByteBuffer?, stride2: Int,
        ) {
            pictures += width
            onPush()
        }
    }

    private class Bridge(val inner: FakeBridgeCore, private val onPush: () -> Unit) : BridgeCore by inner {
        val sounds = AtomicInteger()

        override fun pushAudio(samples: ShortArray, frames: Int, sampleRate: Int, channels: Int) {
            sounds.incrementAndGet()
            onPush()
        }
    }

    private fun PictureSink.give(got: Long, width: Int) =
        take(got, PixelFormat.Nv21, width, 480, 0, listOf(ByteBuffer.allocateDirect(1)), listOf(640))

    private fun Core.send(id: Long, state: CallState = CallState.Active, held: Boolean = false) =
        inner.send(snapshot(id = id, state = state, video = true, held = held, answered = state == CallState.Active))

    private suspend fun Core.up(phone: Phone, id: Long = 1, state: CallState = CallState.Active, held: Boolean = false): Call {
        send(id, state, held)
        awaitTrue("call $id") { phone.calls.value.any { it.id == id && it.state.value == state && it.isOnHold.value == held } }
        return phone.calls.value.single { it.id == id }
    }

    private inner class Shared(onPush: () -> Unit = {}) {
        val bridge = Bridge(FakeBridgeCore(), onPush)
        val cores = HashMap<Account, Core>()
        lateinit var sound: (ShortArray) -> Unit
        lateinit var pictures: PictureSink
        val accounts = Accounts(
            MediaOptions.Automatic, null, bridge,
            { account, _ -> Core(FakeCore().also { it.phoneKey = if (account == a) 100L else 101L }, onPush).also { cores[account] = it } },
            Dispatchers.Default,
            audio = { sound = it; NoAudio }, hasPermission = { true }, camera = { pictures = it; null },
        )
        val phones = listOf(a, b).map { accounts.add(it) }
        fun core(account: Account) = cores.getValue(account)
    }

    /** How long [act] takes on a thread of its own, in ms; 2000 when it has not come back by then. */
    private fun ms(act: () -> Unit): Long {
        val from = System.nanoTime()
        val failure = CopyOnWriteArrayList<Throwable>()
        val acting = thread(isDaemon = true) { runCatching(act).onFailure { failure += it } }
        acting.join(2_000)
        failure.firstOrNull()?.let { throw AssertionError("the command failed", it) }
        return if (acting.isAlive) 2_000 else (System.nanoTime() - from) / 1_000_000
    }

    @Test
    fun noCommandOfAccountsWaitsForAPushThatHangsAlsoInACallback() {
        class Rig(val shared: Shared, val calls: List<Call>)
        val inCallbackToo = mapOf<String, (Rig) -> Unit>(
            "unmute" to { it.shared.phones[0].isMuted = false },
            "mute" to { it.shared.phones[0].isMuted = true },
            "camera off" to { it.shared.phones[0].isCameraEnabled = false },
            "camera off and on" to { it.shared.phones[0].isCameraEnabled = false; it.shared.phones[0].isCameraEnabled = true },
            "resume" to { it.calls[1].resume() },
            "hold" to { it.calls[0].hold() },
            "hangUp" to { it.calls[0].hangUp() },
            "answer" to { rig -> rig.shared.phones[1].calls.value.single { it.state.value == CallState.Incoming }.answer() },
        )
        val others = mapOf<String, (Rig) -> Unit>(
            "focus" to { it.shared.accounts.focus(it.calls[1]) },
            "split" to { it.shared.accounts.split(it.calls[0]) },
            "merge" to { it.shared.accounts.merge(it.calls) },
            "Accounts.hold" to { it.shared.accounts.hold(it.calls[0]) },
            "dial" to { it.shared.accounts.startCall(a, "2005") },
            "a mode" to { rig ->
                rig.shared.bridge.inner.emitMode(100L, 3)
                runBlocking { awaitTrue("the mode") { rig.calls[0].mode.value == Accounts.Mode.Merged } }
            },
            "a call that becomes active" to { rig ->
                rig.shared.core(b).send(2)
                runBlocking { awaitTrue("the call") { rig.shared.phones[1].calls.value.any { it.id == 2L && it.state.value == CallState.Active } } }
            },
            "the end of a call" to { rig ->
                rig.shared.core(a).send(1, CallState.Ended(end(CallEndKind.RemoteHangup)))
                runBlocking { awaitTrue("the end") { rig.calls[0].state.value is CallState.Ended } }
            },
            "a phone's close" to { it.shared.phones[0].close() },
            "remove" to { runBlocking { it.shared.accounts.remove(a) } },
            "close" to { it.shared.accounts.close() },
            "stop" to { runBlocking { it.shared.accounts.stop() } },
        )
        for (callback in listOf(false, true)) for ((name, command) in if (callback) inCallbackToo else inCallbackToo + others) {
            within {
                val held = Held()
                val shared = Shared(held::push)
                val rig = Rig(shared, listOf(shared.core(a).up(shared.phones[0]), shared.core(b).up(shared.phones[1], held = true)))
                shared.core(b).up(shared.phones[1], 2, CallState.Incoming)
                shared.bridge.inner.emitMode(101L, 1)
                awaitTrue("b is held") { rig.calls[1].mode.value == Accounts.Mode.Held || name == "answer" }
                thread(isDaemon = true) { shared.sound(shortArrayOf(1)) }
                thread(isDaemon = true) { shared.pictures.give(PieceOrder.next(), 1) }
                assertTrue("the pushes hang", held.bothInside())
                val took = ms {
                    if (callback) {
                        shared.accounts.onAudio = { _, _ -> command(rig) }
                        shared.bridge.inner.onAudio?.invoke(shortArrayOf(1), 48_000) ?: command(rig)
                    } else {
                        command(rig)
                    }
                }
                val stillHeld = held.bothInside()
                held.open()
                // The devices' own close has a second.
                val limit = if (name == "remove" || name == "stop") 1_800 else 900
                assertTrue("$name (in a callback: $callback) took $took ms", stillHeld && took < limit)
                shared.accounts.stop()
            }
        }
    }

    @Test
    fun noCommandOfAPlainPhoneWaitsForAPushThatHangsAlsoInACallback() {
        val inCallbackToo = mapOf<String, (Core, Phone, Call) -> Unit>(
            "unmute" to { _, phone, _ -> phone.isMuted = false },
            "camera off" to { _, phone, _ -> phone.isCameraEnabled = false },
            "camera off and on" to { _, phone, _ -> phone.isCameraEnabled = false; phone.isCameraEnabled = true },
            "resume" to { _, _, call -> call.resume() },
            "hold" to { _, _, call -> call.hold() },
            "hangUp" to { _, _, call -> call.hangUp() },
            "answer" to { _, phone, _ -> phone.calls.value.single { it.state.value == CallState.Incoming }.answer() },
        )
        val others = mapOf<String, (Core, Phone, Call) -> Unit>(
            "dial" to { _, phone, _ -> phone.startCall("2005") },
            "a call that becomes active" to { core, phone, _ ->
                core.send(2)
                runBlocking { awaitTrue("the call") { phone.calls.value.any { it.id == 2L && it.state.value == CallState.Active } } }
            },
            "close" to { _, phone, _ -> phone.close() },
            "stop" to { _, phone, _ -> runBlocking { phone.stop() } },
        )
        for (callback in listOf(false, true)) for ((name, command) in if (callback) inCallbackToo else inCallbackToo + others) {
            within {
                val held = Held()
                val core = Core(FakeCore(), held::push)
                val phone = Phone(
                    MediaOptions.Automatic, null, core, Dispatchers.Default,
                    devices = { run -> MediaController(MediaOptions.Automatic, NoAudio, null, { true }, run) },
                )
                val call = core.up(phone)
                core.up(phone, 2, CallState.Incoming)
                thread(isDaemon = true) { phone.soundSink(shortArrayOf(1)) }
                thread(isDaemon = true) { phone.pictureSink.give(PieceOrder.next(), 1) }
                assertTrue("the pushes hang", held.bothInside())
                val took = ms {
                    if (callback) {
                        phone.onAudio = { _, _ -> command(core, phone, call) }
                        core.inner.onAudio!!.invoke(1L, shortArrayOf(1), 48_000)
                    } else {
                        command(core, phone, call)
                    }
                }
                val stillHeld = held.bothInside()
                held.open()
                assertTrue("$name (in a callback: $callback) took $took ms", stillHeld && took < if (name == "stop") 1_800 else 900)
                phone.stop()
            }
        }
    }

    /** A routing command that is in the Core holds the Accounts lock: a picture waits for neither. */
    @Test
    fun aPictureWaitsForNoRoutingCommand() = within {
        val shared = Shared()
        val call = shared.core(a).up(shared.phones[0])
        val inside = CountDownLatch(1)
        val release = CountDownLatch(1)
        val blocking = thread(isDaemon = true) {
            synchronizedOn(shared.accounts) {
                inside.countDown()
                release.await(10, TimeUnit.SECONDS)
            }
        }
        assertTrue(inside.await(5, TimeUnit.SECONDS))
        val took = ms { shared.pictures.give(PieceOrder.next(), 7) }
        release.countDown()
        blocking.join(5_000)
        assertEquals("the picture took $took ms", true to listOf(7), (took < 900) to shared.core(a).pictures.toList())
        assertEquals(CallState.Active, call.state.value)
        shared.accounts.stop()
    }

    /** A routing command that is in the Core holds the Accounts lock. */
    @Test
    fun theCamerasSwitchOfAVideoCallWaitsForNoRoutingCommand() = within {
        val shared = Shared()
        shared.core(a).up(shared.phones[0])
        val inside = CountDownLatch(1)
        val release = CountDownLatch(1)
        val blocking = thread(isDaemon = true) {
            synchronizedOn(shared.accounts) {
                inside.countDown()
                release.await(10, TimeUnit.SECONDS)
            }
        }
        assertTrue(inside.await(5, TimeUnit.SECONDS))
        val took = listOf(false, true).map { on -> ms { shared.phones[0].isCameraEnabled = on } }
        release.countDown()
        blocking.join(5_000)
        assertTrue("ms to switch it off, and on: $took", took.all { it < 900 })
        shared.accounts.stop()
    }

    private fun synchronizedOn(accounts: Accounts, body: () -> Unit) {
        val lock = Accounts::class.java.getDeclaredField("lock").apply { isAccessible = true }.get(accounts)!!
        synchronized(lock, body)
    }

    @Test
    fun whatIsInHandForALiveCallGoesOutWhateverIsAskedForAnother() {
        val commands = mapOf<String, suspend (Shared, List<Call>) -> Unit>(
            "b unmutes" to { it, _ -> it.phones[1].isMuted = false },
            "b's call becomes active" to { it, _ -> it.core(b).up(it.phones[1], 2) },
            "b resumes" to { _, calls -> calls[1].resume() },
            "a focus on a is refused" to { it, calls ->
                it.bridge.inner.refuseWith = PhoneError.WrongState
                assertTrue(runCatching { it.accounts.focus(calls[0]) }.isFailure)
                it.bridge.inner.refuseWith = null
            },
            "a resume of a is refused" to { it, calls ->
                it.core(a).inner.refuseWith = PhoneError.WrongState
                assertTrue(runCatching { calls[0].resume() }.isFailure)
                it.core(a).inner.refuseWith = null
            },
            "b is merged with a" to { it, calls -> it.accounts.merge(calls) },
            "a second call of a" to { it, _ -> it.core(a).up(it.phones[0], 2) },
            "a is unmuted, which it was" to { it, _ -> it.phones[0].isMuted = false },
            "a's camera is switched on, which it was" to { it, _ -> it.phones[0].isCameraEnabled = true },
            "b's camera off and on" to { it, _ -> it.phones[1].isCameraEnabled = false; it.phones[1].isCameraEnabled = true },
        )
        for ((name, command) in commands) {
            within {
                val shared = Shared()
                val calls = listOf(shared.core(a).up(shared.phones[0]), shared.core(b).up(shared.phones[1], held = true))
                // Got by the SDK, with the check of its run behind it, and not handed over yet.
                val inHand = CountDownLatch(1)
                val release = CountDownLatch(1)
                val reads = AtomicInteger()
                val reader = thread(isDaemon = true) {
                    org.wisesip.media.readPieces(
                        1, { if (reads.getAndIncrement() == 0) 1 else 0 }, org.wisesip.media.DeviceRuns().begin(),
                    ) { piece ->
                        inHand.countDown()
                        release.await(10, TimeUnit.SECONDS)
                        shared.sound(piece)
                    }
                }
                assertTrue(inHand.await(5, TimeUnit.SECONDS))
                val picture = PieceOrder.next()
                command(shared, calls)
                release.countDown()
                reader.join(5_000)
                shared.pictures.give(picture, 7)
                assertEquals("a's sound and picture when $name", 1 to listOf(7), shared.bridge.sounds.get() to shared.core(a).pictures.toList())
                shared.accounts.stop()
            }
        }
    }
}
