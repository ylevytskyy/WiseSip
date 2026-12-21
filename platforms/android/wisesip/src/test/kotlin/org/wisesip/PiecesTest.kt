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
import org.wisesip.internal.CoreBridge
import org.wisesip.media.AudioDriver
import org.wisesip.media.DeviceRuns
import org.wisesip.media.MediaController
import org.wisesip.media.PictureSink
import org.wisesip.media.PieceOrder
import org.wisesip.media.readPieces

/**
 * A picture from before a far end began to see is not for it, but one in hand is not dropped for another listener; the
 * sound from before a command is for the Core to drop (R18); and no run of a device feeds a later one (R15).
 */
class PiecesTest {
    /** So that what hangs, or never comes, fails its test. */
    @get:org.junit.Rule
    val limit: org.junit.rules.Timeout = org.junit.rules.Timeout.seconds(60)

    private val a = Account("2001", "pw", "test")
    private val b = Account("2003", "pw", "test")

    private fun within(body: suspend CoroutineScope.() -> Unit) = runBlocking(Dispatchers.Default) { withTimeout(30_000, body) }

    private suspend fun awaitTrue(what: String, condition: () -> Boolean) {
        val until = System.nanoTime() + 3_000_000_000L
        while (!condition()) {
            if (System.nanoTime() > until) throw AssertionError("timed out waiting for $what")
            delay(1)
        }
    }

    /** Writes down what is pushed, and runs [onPush] in each push. */
    private class Core(val inner: FakeCore) : CoreBridge by inner {
        val pushed = CopyOnWriteArrayList<String>()

        @Volatile
        var onPush: () -> Unit = {}

        override fun pushAudio(samples: ShortArray, frames: Int, sampleRate: Int, channels: Int) {
            onPush()
            pushed += "sound ${samples[0]}"
        }

        override fun pushVideo(
            format: Int, width: Int, height: Int, rotation: Int,
            plane0: ByteBuffer, stride0: Int, plane1: ByteBuffer?, stride1: Int, plane2: ByteBuffer?, stride2: Int,
        ) {
            onPush()
            pushed += "picture $width"
        }

        override fun setMuted(muted: Boolean) {
            pushed += "muted $muted"
        }

        override fun setCameraEnabled(enabled: Boolean) {
            pushed += "camera $enabled"
        }
    }

    private object NoAudio : AudioDriver {
        override fun start(microphone: Boolean) = true
        override fun stop() = Unit
        override fun play(samples: ShortArray, sampleRate: Int) = Unit
    }

    private fun plain(core: Core) = Phone(
        MediaOptions.Automatic, null, core, Dispatchers.Default,
        devices = { run -> MediaController(MediaOptions.Automatic, NoAudio, null, { true }, run) },
    )

    private suspend fun Core.up(phone: Phone, id: Long = 1, video: Boolean = true): Call {
        inner.send(snapshot(id = id, state = CallState.Active, video = video, answered = true))
        awaitTrue("call $id") { phone.calls.value.any { it.id == id && it.state.value == CallState.Active && it.hasVideo.value == video } }
        return phone.calls.value.single { it.id == id }
    }

    private fun PictureSink.give(got: Long, width: Int) =
        take(got, PixelFormat.Nv21, width, 480, 0, listOf(ByteBuffer.allocateDirect(1)), listOf(640))

    private suspend fun Core.hold(call: Call) {
        inner.send(snapshot(id = call.id, state = CallState.Active, video = true, held = true, answered = true))
        awaitTrue("the hold") { call.isOnHold.value }
    }

    @Test
    fun aPlainPhonesOldPictureIsNotForAFarEndThatBeginsToSeeAndNothingElseIsDropped() {
        class Case(
            val name: String,
            val dropped: Boolean,
            val prepare: suspend (Core, Call) -> Unit = { _, _ -> },
            val act: suspend (Core, Phone, Call) -> Unit,
        )
        val onHold: suspend (Core, Call) -> Unit = { core, call -> core.hold(call) }
        val cases = listOf(
            Case("a resume", true, onHold) { _, _, call -> call.resume() },
            Case("a call beside a held one", true, onHold) { core, phone, _ -> core.up(phone, 2) },
            Case("the next call", true) { core, phone, call ->
                core.inner.send(snapshot(id = 1, state = CallState.Ended(end(CallEndKind.RemoteHangup)), video = true, answered = true))
                awaitTrue("the end") { call.state.value is CallState.Ended }
                core.up(phone, 2)
            },
            Case("video again", true) { core, phone, _ -> core.up(phone, video = false); core.up(phone) },
            Case("off and on", true) { _, phone, _ -> phone.isCameraEnabled = false; phone.isCameraEnabled = true },
            // The far end sees already, and the picture in hand is for it.
            Case("a resume of a call that is not held", false) { _, _, call -> call.resume() },
            Case("a call beside one that gets pictures", false) { core, phone, _ -> core.up(phone, 2) },
            Case("a call without video beside a held one", false, onHold) { core, phone, _ -> core.up(phone, 2, video = false) },
            Case("on, which it was", false) { _, phone, _ -> phone.isCameraEnabled = true },
            Case("an unmute", false) { _, phone, _ -> phone.isMuted = false },
            Case("a mute", false) { _, phone, _ -> phone.isMuted = true },
            Case("a hold", false) { _, _, call -> call.hold() },
            Case("what the Core tells of a call that goes on", false) { core, _, call -> core.hold(call) },
            Case("the same of a held call", false, onHold) { core, phone, _ ->
                core.inner.send(snapshot(id = 1, state = CallState.Active, video = true, held = true, remoteHeld = true, answered = true))
                awaitTrue("the change") { phone.calls.value.single().isRemoteOnHold.value }
            },
        )
        for (case in cases) {
            within {
                val core = Core(FakeCore())
                val phone = plain(core)
                val call = core.up(phone)
                case.prepare(core, call)
                val got = PieceOrder.next()
                case.act(core, phone, call)
                core.pushed.clear()
                phone.soundSink(shortArrayOf(1))
                phone.pictureSink.give(got, 1)
                phone.pictureSink.give(PieceOrder.next(), 2)
                assertEquals(case.name, listOfNotNull("sound 1", "picture 1".takeIf { !case.dropped }, "picture 2"), core.pushed.toList())
                phone.close()
            }
        }
    }

    @Test
    fun aPlainPhonePushesNoPictureWhileItsCameraIsOffItHasNoVideoCallOrItStops() = within {
        val core = Core(FakeCore())
        val phone = plain(core)
        phone.pictureSink.give(PieceOrder.next(), 1)
        val call = core.up(phone, video = false)
        phone.pictureSink.give(PieceOrder.next(), 2)
        core.up(phone)
        phone.isCameraEnabled = false
        phone.pictureSink.give(PieceOrder.next(), 3)
        phone.isCameraEnabled = true
        phone.pictureSink.give(PieceOrder.next(), 4)
        call.hangUp()
        phone.pictureSink.give(PieceOrder.next(), 5)
        core.up(phone, 2)
        phone.pictureSink.give(PieceOrder.next(), 6)
        phone.close()
        phone.pictureSink.give(PieceOrder.next(), 7)
        assertEquals(listOf("picture 4", "picture 6"), core.pushed.filter { it.startsWith("picture") })
    }

    private inner class Shared {
        val bridge = FakeBridgeCore()
        val cores = HashMap<Account, Core>()
        lateinit var sound: (ShortArray) -> Unit
        lateinit var pictures: PictureSink
        val accounts = Accounts(
            MediaOptions.Automatic, null, bridge,
            { account, _ -> Core(FakeCore().also { it.phoneKey = if (account == a) 100L else 101L }).also { cores[account] = it } },
            Dispatchers.Default,
            audio = { sound = it; NoAudio }, hasPermission = { true }, camera = { pictures = it; null },
        )
        val phones = listOf(a, b).map { accounts.add(it) }

        fun sounds() = bridge.commands.count { it.startsWith("pushAudio") }
    }

    @Test
    fun theSharedCamerasOldPictureIsNotForAFarEndThatBeginsToSeeAndNothingElseIsDropped() {
        class Case(val name: String, val dropped: Boolean, val heldBy: String = "", val act: suspend (Shared, List<Call>) -> Unit)
        val cases = listOf(
            Case("a resume", true, "SIP") { _, calls -> calls[0].resume() },
            Case("a focus on a call that SIP holds", true, "SIP") { it, calls -> it.accounts.focus(calls[0]) },
            Case("a focus on a call that only the Bridge holds", true, "Bridge") { it, calls -> it.accounts.focus(calls[0]) },
            Case("a split", true, "Bridge") { it, calls -> it.accounts.split(calls[0]) },
            Case("a merge", true, "Bridge") { it, calls -> it.accounts.merge(calls) },
            // The far end sees already.
            Case("a focus on a call that is not held", false) { it, calls -> it.accounts.focus(calls[0]) },
            Case("a split of a call that is not held", false) { it, calls -> it.accounts.split(calls[0]) },
            Case("a merge with a call that is not held", false) { it, calls -> it.accounts.merge(calls) },
            Case("a focus on another call", false, "SIP") { it, calls -> it.accounts.focus(calls[1]) },
            Case("a new call beside it", false) { it, _ -> it.cores.getValue(a).up(it.phones[0], 2) },
            Case("an unmute", false, "SIP") { it, _ -> it.phones[0].isMuted = false },
            Case("a hold of a held call, which tries SIP again", false, "SIP") { it, calls -> it.accounts.hold(calls[0]) },
            Case("a merge that is refused here", false, "SIP") { it, calls ->
                runCatching { it.accounts.merge(listOf(calls[0], Phone.preview().previewCall())) }
            },
        )
        for (case in cases) {
            within {
                val shared = Shared()
                val calls = listOf(a, b).mapIndexed { n, account -> shared.cores.getValue(account).up(shared.phones[n]) }
                if (case.heldBy == "SIP") shared.cores.getValue(a).hold(calls[0])
                if (case.heldBy == "Bridge") {
                    shared.bridge.emitMode(100L, 1)
                    awaitTrue("the mode") { calls[0].mode.value == Accounts.Mode.Held }
                }
                val got = PieceOrder.next()
                case.act(shared, calls)
                val before = shared.sounds()
                shared.sound(shortArrayOf(1))
                assertEquals("${case.name}: the sound", 1, shared.sounds() - before)
                shared.pictures.give(got, 1)
                shared.pictures.give(PieceOrder.next(), 2)
                assertEquals(
                    "${case.name}: a's pictures", listOfNotNull("picture 1".takeIf { !case.dropped }, "picture 2"),
                    shared.cores.getValue(a).pushed.filter { it.startsWith("picture") },
                )
                shared.accounts.stop()
            }
        }
    }

    @Test
    fun aReaderThatOutlivesItsRunNeverPushesIntoTheNextOne() {
        for (next in listOf(true, false)) {
            val runs = DeviceRuns()
            val pushed = CopyOnWriteArrayList<Int>()
            val sink = { piece: ShortArray -> pushed += piece[0].toInt(); Unit }
            val inRead = CountDownLatch(1)
            val release = CountDownLatch(1)
            val reads = AtomicInteger()
            val old = runs.begin()
            val reader = thread(isDaemon = true) {
                readPieces(1, { piece ->
                    piece[0] = reads.incrementAndGet().toShort()
                    if (reads.get() == 2) {
                        inRead.countDown()
                        release.await(5, TimeUnit.SECONDS)
                    }
                    1
                }, old, sink)
            }
            assertTrue(inRead.await(5, TimeUnit.SECONDS))
            runs.end()
            val new = if (next) runs.begin() else null
            release.countDown()
            reader.join(5_000)
            assertTrue("the old reader goes on", !reader.isAlive)
            new?.push { pushed += 100 }
            assertEquals("another run has begun: $next", listOfNotNull(1, 100.takeIf { next }), pushed.toList())
        }
    }

    @Test
    fun noRunWaitsForAPushThatHangsWhatComesMeanwhileIsDroppedAndTheNewRunsStartsAfterIt() {
        for (how in listOf("begin", "follow")) {
            val runs = DeviceRuns()
            val log = CopyOnWriteArrayList<String>()
            val inside = CountDownLatch(1)
            val release = CountDownLatch(1)
            val old = runs.begin()
            val pushing = thread(isDaemon = true) {
                old.push {
                    inside.countDown()
                    release.await(10, TimeUnit.SECONDS)
                    log += "old"
                }
            }
            assertTrue(inside.await(5, TimeUnit.SECONDS))
            val meanwhile = thread(isDaemon = true) {
                old.push { log += "another of the old run" }
                val new = if (how == "begin") {
                    runs.end()
                    runs.begin()
                } else {
                    runs.follow(old)
                }
                new.push { log += "dropped" }
                old.push { log += "late" }
                release.countDown()
                pushing.join(5_000)
                old.push { log += "later" }
                new.push { log += "new" }
            }
            meanwhile.join(8_000)
            val waited = release.count == 1L
            release.countDown()
            listOf(pushing, meanwhile).forEach { it.join(5_000) }
            assertTrue("$how: something waited for the push", !waited)
            assertEquals(how, listOf("old", "new"), log.toList())
        }
    }

    /** A reader's or an analyzer's thread can be interrupted too. */
    @Test
    fun anInterruptFlagChangesNoPushAndStays() {
        val seen = CopyOnWriteArrayList<Boolean>()
        thread(isDaemon = true) {
            Thread.currentThread().interrupt()
            val run = DeviceRuns().begin()
            run.push { seen += true }
            seen += Thread.currentThread().isInterrupted
        }.join(5_000)
        assertEquals("pushed, and the flag after it", listOf(true, true), seen.toList())
    }

    /** The old run's push is between its first check and the lock when the new run begins and pushes. */
    @Test
    fun aPushChecksItsRunUnderTheLock() {
        val checked = CountDownLatch(1)
        val goOn = CountDownLatch(1)
        val late = java.util.concurrent.atomic.AtomicReference<Thread>()
        val runs = DeviceRuns {
            if (Thread.currentThread() === late.get()) {
                checked.countDown()
                goOn.await(10, TimeUnit.SECONDS)
            }
        }
        val log = CopyOnWriteArrayList<String>()
        val old = runs.begin()
        val pushing = thread(isDaemon = true, start = false) { old.push { log += "old" } }
        late.set(pushing)
        pushing.start()
        assertTrue(checked.await(5, TimeUnit.SECONDS))
        runs.begin().push { log += "new" }
        goOn.countDown()
        pushing.join(5_000)
        assertTrue("the old push is stuck", !pushing.isAlive)
        assertEquals(listOf("new"), log.toList())
    }

    @Test
    fun aRunThatTakesThePlaceOfAnotherPushesAndOneOfAnEndedRunNever() {
        val runs = DeviceRuns()
        fun pushes(run: DeviceRuns.Run): Boolean {
            var did = false
            run.push { did = true }
            return did
        }
        val first = runs.begin()
        val turned = runs.follow(first)
        assertEquals(listOf(false, true), listOf(first, turned).map(::pushes))
        runs.end() // a stop, with an open still on its way
        val late = runs.follow(turned)
        assertEquals(listOf(false, false), listOf(turned, late).map(::pushes))
        val second = runs.begin()
        assertEquals("an old start opens", false, pushes(runs.follow(late)))
        assertEquals(true, pushes(second))
    }

    @Test
    fun onlyWholePiecesAreGivenUntilAReadFails() {
        val run = DeviceRuns().begin()
        val given = CopyOnWriteArrayList<Int>()
        val counts = listOf(2, 1, 2, 0, 2)
        val reads = AtomicInteger()
        readPieces(2, { piece -> piece[0] = reads.get().toShort(); counts[reads.getAndIncrement()] }, run) { piece -> given += piece[0].toInt() }
        assertEquals("ends at the read of 0", listOf(0, 2), given.toList())
    }

    /** Readers read and push, also after their runs, while others begin. */
    @Test
    fun whateverRacesNoRunPushesOnceALaterOneHasPushedAndNoTwoPushAtOnce() {
        val runs = DeviceRuns()
        val newest = AtomicInteger() // the newest run that has pushed
        val inPush = AtomicInteger()
        val wrong = CopyOnWriteArrayList<String>()
        val pushes = AtomicInteger()
        val over = java.util.concurrent.atomic.AtomicBoolean()
        val readers = CopyOnWriteArrayList<Thread>()
        for (number in 1..200) {
            val run = runs.begin()
            readers += thread(isDaemon = true) {
                readPieces(1, { if (over.get()) 0 else { Thread.yield(); 1 } }, run) {
                    if (inPush.incrementAndGet() > 1) wrong += "run $number beside another"
                    if (newest.getAndSet(number) > number) wrong += "run $number after a later one"
                    pushes.incrementAndGet()
                    Thread.yield()
                    inPush.decrementAndGet()
                }
            }
            Thread.sleep(1)
            if (number % 2 == 0) runs.end()
        }
        over.set(true)
        readers.forEach { it.join(5_000) }
        assertTrue("stuck", readers.none { it.isAlive })
        assertEquals(emptyList<String>(), wrong.take(5))
        println("PIECES pushes=${pushes.get()}")
        assertTrue("only ${pushes.get()} pushes", pushes.get() > 1_000)
    }
}
