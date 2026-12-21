package org.wisesip

import java.nio.ByteBuffer
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import kotlin.concurrent.thread
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.wisesip.internal.CoreBridge
import org.wisesip.media.AudioDriver
import org.wisesip.media.CallKeeper
import org.wisesip.media.CameraDriver
import org.wisesip.media.MediaController
import org.wisesip.media.PictureSink

/** The devices at the end of calls (R17), and which phones get the pictures of the one camera (R14, R15). */
class AccountsDevicesTest {
    private val a = Account("2001", "pw", "test")
    private val b = Account("2003", "pw", "test")

    private fun within(body: suspend CoroutineScope.() -> Unit) = runBlocking(Dispatchers.Default) { withTimeout(30_000, body) }

    private suspend fun awaitTrue(what: String, condition: () -> Boolean) {
        val until = System.nanoTime() + 3_000_000_000L
        while (!condition()) {
            if (System.nanoTime() > until) throw AssertionError("timed out waiting for $what")
            delay(2)
        }
    }

    /** What the devices and the phones did, in one order. */
    private class Log {
        val lines = CopyOnWriteArrayList<String>()
        fun of(prefix: String) = lines.filter { it.startsWith(prefix) }.map { it.removePrefix(prefix) }
    }

    private class Audio(
        private val log: Log,
        private val closing: () -> Unit = {},
        private val opening: () -> Unit = {},
    ) : AudioDriver {
        override fun start(microphone: Boolean): Boolean {
            log.lines += "audio start"
            opening()
            return true
        }
        override fun stop() {
            closing()
            log.lines += "audio stop"
        }
        override fun play(samples: ShortArray, sampleRate: Int) = Unit
    }

    private class Camera(
        private val log: Log,
        private val closing: () -> Unit = {},
        private val opening: () -> Unit = {},
    ) : CameraDriver {
        override fun start(): Boolean {
            log.lines += "camera start"
            opening()
            return true
        }
        override fun stop() {
            closing()
            log.lines += "camera stop"
        }
        override fun reclaim() = Unit
        override fun setFacing(facing: CameraFacing) = Unit
    }

    /** What the devices do besides being written down. */
    private class Acts(
        val closeAudio: () -> Unit = {},
        val closeCamera: () -> Unit = {},
        val openAudio: () -> Unit = {},
        val openCamera: () -> Unit = {},
    )

    private fun Log.devices(acts: Acts) =
        Audio(this, acts.closeAudio, acts.openAudio) to Camera(this, acts.closeCamera, acts.openCamera)

    /** A phone of its own with these devices. */
    private fun plainPhone(core: CoreBridge, log: Log, acts: Acts = Acts()): Phone {
        val (audio, camera) = log.devices(acts)
        return Phone(
            MediaOptions.Automatic, null, core, Dispatchers.Default,
            devices = { run -> MediaController(MediaOptions.Automatic, audio, camera, { true }, run) },
        )
    }

    /** A phone whose stop takes until [gate] opens, as with a silent server: its calls end only then. */
    private class HeldCore(val inner: FakeCore, private val name: String, private val log: Log) : CoreBridge by inner {
        val gate = CompletableDeferred<Unit>()
        private val asked = AtomicBoolean()
        private val done = CompletableDeferred<Unit>()

        /** Whether the Core tells the end of the call at the stop; its events can be lost. */
        @Volatile
        var tellsTheEnd = true

        /** Runs inside each push of a picture. */
        @Volatile
        var onPicture: () -> Unit = {}

        override fun pushVideo(
            format: Int, width: Int, height: Int, rotation: Int,
            plane0: ByteBuffer, stride0: Int, plane1: ByteBuffer?, stride1: Int, plane2: ByteBuffer?, stride2: Int,
        ) {
            log.lines += "picture $name"
            onPicture()
        }

        override fun requestStop() {
            if (!asked.compareAndSet(false, true)) return
            log.lines += "asked $name"
            CoroutineScope(Dispatchers.IO).launch {
                gate.await()
                if (tellsTheEnd) {
                    inner.send(snapshot(id = 1, state = CallState.Ended(end(CallEndKind.LocalHangup)), video = true, answered = true))
                }
                inner.stop()
                done.complete(Unit)
            }
        }

        override suspend fun stop() {
            requestStop()
            done.await()
        }
    }

    /** The service that keeps the process in the foreground; refuses to start while [refuse] is set. */
    private class Keeper(private val log: Log) : CallKeeper {
        @Volatile
        var refuse = false

        override fun start(): Boolean {
            log.lines += if (refuse) "service refused" else "service start"
            return !refuse
        }

        override fun stop() {
            log.lines += "service stop"
        }
    }

    private inner class Rig(acts: Acts = Acts(), private val media: MediaOptions = MediaOptions.Automatic) {
        constructor(closing: () -> Unit) : this(Acts(closeAudio = closing))

        val log = Log()
        val keeper = Keeper(log)
        val bridge = FakeBridgeCore()
        val cores = ConcurrentHashMap<Account, HeldCore>()
        private var sink: PictureSink? = null
        val accounts = Accounts(
            media, null, bridge,
            { account, _ ->
                HeldCore(FakeCore().also { it.phoneKey = if (account == a) 100L else 101L }, account.user, log).also { cores[account] = it }
            },
            Dispatchers.Default,
            audio = { log.devices(acts).first },
            hasPermission = { true },
            camera = { onPicture -> log.devices(acts).second.also { sink = onPicture } },
            keeper = keeper,
        )
        val phones = listOf(a, b).map { accounts.add(it) }

        fun phone(account: Account) = phones[if (account == a) 0 else 1]

        /** One buffer for all: making one takes long enough to let in who waits between two pictures. */
        private val planes = listOf(ByteBuffer.allocateDirect(1))
        private val strides = listOf(640)

        fun picture() = sink!!.invoke(PixelFormat.Nv21, 640, 480, 0, planes, strides)

        /** The users whose phones got one picture that comes now. */
        fun pictured(): List<String> {
            val before = log.of("picture ").size
            picture()
            return log.of("picture ").drop(before)
        }

        suspend fun active(account: Account, video: Boolean): Call {
            cores.getValue(account).inner.send(snapshot(id = 1, state = CallState.Active, video = video, answered = true))
            awaitTrue("the call of ${account.user}") { phone(account).calls.value.any { it.state.value == CallState.Active } }
            if (video) awaitTrue("the camera") { log.of("camera ").lastOrNull() == "start" }
            if (media != MediaOptions.Custom) awaitTrue("the audio") { log.of("audio ").lastOrNull() == "start" }
            return phone(account).calls.value.single()
        }

        suspend fun finish() {
            cores.values.forEach { it.gate.complete(Unit) }
            accounts.stop()
        }
    }

    /** What the ends of a's call that the app asks for are, each with the call not told as ended yet. */
    private val ends: Map<String, suspend (Rig, CoroutineScope) -> Unit> = mapOf(
        "remove" to { rig, scope -> scope.launch { rig.accounts.remove(a) } },
        "the app's stop of the phone" to { rig, scope -> scope.launch { rig.phone(a).stop() } },
        "the app's close of the phone" to { rig, _ -> rig.phone(a).close() },
        "a hang-up" to { rig, _ -> rig.phone(a).calls.value.single().hangUp() },
    )

    /**
     * A locked Android phone runs a process without a foreground service in the background, where its threads wake up
     * late and calls send silence: the service runs while any account has an active call, also when the app makes the
     * audio itself.
     */
    @Test
    fun theCallServiceRunsFromTheFirstActiveCallOfAnyAccountUntilTheLastBeginsToEnd() {
        for (media in listOf(MediaOptions.Automatic, MediaOptions.Custom)) {
            for ((name, end) in ends) {
                within {
                    val rig = Rig(media = media)
                    assertEquals("$media, $name: no call, no service", emptyList<String>(), rig.log.of("service "))
                    rig.active(a, video = false)
                    awaitTrue("the service ($media, $name)") { rig.log.of("service ") == listOf("start") }
                    rig.active(b, video = false)
                    val scope = CoroutineScope(Dispatchers.Default)
                    end(rig, scope)
                    delay(100)
                    assertEquals("$media, $name: b's call still needs it", listOf("start"), rig.log.of("service "))
                    rig.phone(b).calls.value.single().hangUp()
                    awaitTrue("the service to stop ($media, $name): ${rig.log.lines}") { rig.log.of("service ") == listOf("start", "stop") }
                    rig.finish()
                    assertEquals("$media, $name", listOf("start", "stop"), rig.log.of("service "))
                    scope.cancel()
                }
            }
        }
    }

    @Test
    fun aStopEndsTheCallService() = within {
        val rig = Rig()
        rig.active(a, video = false)
        awaitTrue("the service") { rig.log.of("service ") == listOf("start") }
        rig.finish()
        assertEquals(listOf("start", "stop"), rig.log.of("service "))
    }

    /** Android 12 and later refuse a foreground service to an app in the background: the call goes on without it. */
    @Test
    fun aRefusedCallServiceLeavesTheAudioAndIsAskedForAgainByTheNextCall() = within {
        val rig = Rig()
        rig.keeper.refuse = true
        rig.active(a, video = false)
        awaitTrue("the refusal") { rig.log.of("service ").firstOrNull() == "refused" }
        assertEquals(listOf("start"), rig.log.of("audio "))
        rig.keeper.refuse = false
        rig.active(b, video = false)
        awaitTrue("the service at the next call: ${rig.log.lines}") { rig.log.of("service ").lastOrNull() == "start" }
        assertEquals(listOf("start"), rig.log.of("audio "))
        rig.finish()
        assertEquals("stop", rig.log.of("service ").last())
    }

    @Test
    fun theDevicesCloseAsTheOnlyCallBeginsToEndAndNotWhenItHasEnded() {
        for ((name, end) in ends) {
            within {
                val rig = Rig()
                val call = rig.active(a, video = true)
                val scope = CoroutineScope(Dispatchers.Default)
                end(rig, scope)
                awaitTrue("the microphone to close at $name") { rig.log.of("audio ") == listOf("start", "stop") }
                awaitTrue("the camera to close at $name") { rig.log.of("camera ") == listOf("start", "stop") }
                assertEquals("the call has not ended yet ($name)", CallState.Active, call.state.value)
                assertEquals("a picture that comes late ($name)", emptyList<String>(), rig.pictured())
                // What the Core still tells of the call opens nothing again.
                rig.cores.getValue(a).inner.send(snapshot(id = 1, state = CallState.Active, video = true, held = true, answered = true))
                awaitTrue("the change") { call.isOnHold.value }
                delay(50)
                rig.finish()
                assertEquals("$name: ${rig.log.lines}", listOf("start", "stop"), rig.log.of("audio "))
                assertEquals("$name: ${rig.log.lines}", listOf("start", "stop"), rig.log.of("camera "))
                scope.cancel()
            }
        }
    }

    @Test
    fun theDevicesThatAnotherAccountsCallNeedsStayOpen() {
        for ((name, end) in ends) {
            for (video in listOf(true, false)) {
                within {
                    val rig = Rig()
                    rig.active(a, video = true)
                    rig.active(b, video = video)
                    val scope = CoroutineScope(Dispatchers.Default)
                    end(rig, scope)
                    val camera = if (video) listOf("start") else listOf("start", "stop")
                    if (!video) awaitTrue("the camera to close at $name") { rig.log.of("camera ") == camera }
                    awaitTrue("no picture for a any more ($name)") { "2001" !in rig.pictured() }
                    assertEquals("$name, b has video: $video", if (video) listOf("2003") else emptyList(), rig.pictured())
                    delay(100)
                    assertEquals("$name, b has video: $video", listOf("start"), rig.log.of("audio "))
                    assertEquals("$name, b has video: $video", camera, rig.log.of("camera "))
                    rig.finish()
                    assertEquals(listOf("start", "stop"), rig.log.of("audio "))
                    assertEquals(listOf("start", "stop"), rig.log.of("camera "))
                    scope.cancel()
                }
            }
        }
    }

    @Test
    fun aDeviceThatIsSlowToCloseDelaysNoPhonesStopAndIsClosedWhenTheRemovalReturns() = within {
        val closing = CountDownLatch(1)
        val rig = Rig(closing = { closing.await(5, TimeUnit.SECONDS) })
        rig.active(a, video = true)
        rig.cores.getValue(a).tellsTheEnd = false // which would wait for the device too, and the phone's stop for it
        rig.cores.getValue(a).gate.complete(Unit)
        val removal = async { rig.accounts.remove(a) }
        awaitTrue("the phone's stop") { "asked 2001" in rig.log.lines }
        delay(300)
        assertTrue("the removal returned with the microphone open", removal.isActive)
        closing.countDown()
        removal.await()
        assertEquals(listOf("start", "stop"), rig.log.of("audio "))
        assertEquals(listOf("start", "stop"), rig.log.of("camera "))
        rig.finish()
    }

    @Test
    fun aHangUpThatIsRefusedLeavesTheDevicesOpen() = within {
        val rig = Rig()
        val call = rig.active(a, video = true)
        rig.cores.getValue(a).inner.refuseWith = PhoneError.NoSuchCall
        assertEquals(PhoneError.NoSuchCall, (runCatching { call.hangUp() }.exceptionOrNull() as PhoneException).error)
        delay(100)
        assertEquals(listOf("audio start", "camera start", "service start"), rig.log.lines.filter { "picture" !in it }.sorted())
        assertEquals(listOf("2001"), rig.pictured())
        rig.finish()
    }

    @Test
    fun aStopClosesTheDevicesBeforeItAsksThePhonesAndNoPictureComesAfterItHasBegun() {
        for (removing in listOf(false, true)) {
            within {
                val rig = Rig()
                rig.active(a, video = true)
                rig.active(b, video = true)
                val removal = if (removing) async { rig.accounts.remove(a) } else null
                if (removing) awaitTrue("the removal") { "asked 2001" in rig.log.lines }
                rig.accounts.close()
                assertEquals(emptyList<String>(), rig.pictured())
                awaitTrue("both phones asked") { rig.log.lines.containsAll(listOf("asked 2001", "asked 2003")) }
                val order = rig.log.lines.toList()
                assertTrue("$order", order.indexOf("audio stop") in 0 until order.indexOf("asked 2003"))
                assertTrue("$order", order.indexOf("camera stop") in 0 until order.indexOf("asked 2003"))
                rig.finish()
                removal?.await()
                assertEquals(listOf("start", "stop"), rig.log.of("audio "))
            }
        }
    }

    @Test
    fun aPictureGoesOnlyToAnActiveVideoCallAlsoAroundItsStartAndItsEnd() = within {
        val rig = Rig()
        rig.active(b, video = true) // the camera runs all the time
        val core = rig.cores.getValue(a).inner
        val phone = rig.phone(a)
        for (state in listOf(CallState.Incoming, CallState.Active)) {
            core.send(snapshot(id = 1, state = state, video = state == CallState.Incoming, answered = state == CallState.Active))
            awaitTrue("$state") { phone.calls.value.singleOrNull()?.state?.value == state }
            assertEquals("$state, video: ${state == CallState.Incoming}", listOf("2003"), rig.pictured())
        }
        core.send(snapshot(id = 1, state = CallState.Active, video = true, answered = true))
        awaitTrue("the video") { phone.calls.value.single().hasVideo.value }
        assertEquals(listOf("2001", "2003"), rig.pictured())
        phone.isCameraEnabled = false
        assertEquals(listOf("2003"), rig.pictured())
        phone.isCameraEnabled = true

        // Between the moment the end is known here and the moment the call shows it.
        val call = phone.calls.value.single()
        rig.bridge.emitMode(100L, 2)
        awaitTrue("the mode") { call.mode.value == Accounts.Mode.Private }
        val atEnd = CompletableDeferred<Pair<CallState, List<String>>>()
        val scope = CoroutineScope(Dispatchers.Unconfined)
        scope.launch { call.mode.collect { if (it == Accounts.Mode.Idle) atEnd.complete(call.state.value to rig.pictured()) } }
        core.send(snapshot(id = 1, state = CallState.Ended(end(CallEndKind.RemoteHangup)), video = true, answered = true))
        assertEquals(CallState.Active to listOf("2003"), atEnd.await())

        // The next call starts without a picture until it is active.
        core.send(snapshot(id = 2, video = true))
        awaitTrue("the next call") { phone.calls.value.singleOrNull()?.id == 2L }
        assertEquals(listOf("2003"), rig.pictured())
        scope.cancel()
        rig.finish()
    }

    /** a's picture is being handed over, and b's comes after it. */
    private suspend fun whileAPictureIsPushed(rig: Rig, act: suspend () -> Unit): List<String> {
        val inside = CountDownLatch(1)
        val release = CountDownLatch(1)
        rig.cores.getValue(a).onPicture = {
            inside.countDown()
            release.await(20, TimeUnit.SECONDS)
        }
        val from = rig.log.of("picture ").size
        val pushing = thread(isDaemon = true) { rig.picture() }
        assertTrue(inside.await(5, TimeUnit.SECONDS))
        val failure = runCatching { withTimeout(1_500) { act() } }
        assertTrue("the push has ended: this shows nothing", pushing.isAlive && release.count == 1L)
        release.countDown()
        pushing.join(5_000)
        rig.cores.getValue(a).onPicture = {}
        failure.getOrThrow()
        return rig.log.of("picture ").drop(from)
    }

    @Test
    fun aRemovalAndAStopWaitForNoPictureAndOnlyTheOneInHandFollowsThem() {
        for (stop in listOf(false, true)) {
            within {
                val rig = Rig()
                rig.active(a, video = true)
                rig.active(b, video = true)
                val ending = CompletableDeferred<kotlinx.coroutines.Deferred<Unit>>()
                val pictures = whileAPictureIsPushed(rig) {
                    ending.complete(CoroutineScope(Dispatchers.IO).async { if (stop) rig.accounts.stop() else rig.accounts.remove(b) })
                    awaitTrue("the phone to be asked") { "asked 2003" in rig.log.lines }
                }
                assertEquals("stop: $stop, b's push was still to come", listOf("2001"), pictures)
                assertEquals(if (stop) emptyList() else listOf("2001"), rig.pictured())
                rig.cores.values.forEach { it.gate.complete(Unit) }
                ending.await().await()
                rig.finish()
            }
        }
    }

    /** The same on a phone of its own, whose devices are not shared. */
    @Test
    fun thePlainPhonesDevicesCloseAtItsStopAndAtAHangUpAndStayClosed() {
        for (stop in listOf(true, false)) {
            within {
                val log = Log()
                val core = HeldCore(FakeCore(), "plain", log)
                val phone = plainPhone(core, log)
                core.inner.send(snapshot(id = 1, state = CallState.Active, video = true, answered = true))
                awaitTrue("the devices") { log.lines.containsAll(listOf("audio start", "camera start")) }
                val call = phone.calls.value.single()
                if (stop) phone.close() else call.hangUp()
                awaitTrue("the devices to close (stop: $stop): ${log.lines}") { log.lines.containsAll(listOf("audio stop", "camera stop")) }
                core.inner.send(snapshot(id = 1, state = CallState.Active, video = true, held = true, answered = true))
                awaitTrue("the change") { call.isOnHold.value }
                delay(50)
                assertEquals("stop: $stop", listOf("start", "stop"), log.of("audio "))
                assertEquals("stop: $stop", listOf("start", "stop"), log.of("camera "))
                core.gate.complete(Unit)
                phone.stop()
            }
        }
    }

    /** hangUp is allowed in a callback of the Core, so it takes no lock that app code can hold. */
    @Test
    fun aHangUpDoesNotWaitForThePhonesLock() = within {
        val log = Log()
        val core = HeldCore(FakeCore(), "plain", log)
        val phone = plainPhone(core, log)
        core.inner.send(snapshot(id = 1, state = CallState.Active, answered = true))
        awaitTrue("the call") { phone.calls.value.size == 1 }
        val call = phone.calls.value.single()
        val inside = CountDownLatch(1)
        val release = CountDownLatch(1)
        val scope = CoroutineScope(Dispatchers.Unconfined)
        scope.launch {
            phone.calls.collect {
                if (it.size == 2) {
                    inside.countDown()
                    release.await(10, TimeUnit.SECONDS)
                }
            }
        }
        core.inner.send(snapshot(id = 2))
        assertTrue(inside.await(5, TimeUnit.SECONDS))
        val hanging = thread(isDaemon = true) { call.hangUp() }
        hanging.join(2_000)
        val waited = hanging.isAlive
        release.countDown()
        scope.cancel()
        assertTrue("hangUp waited for app code", !waited)
        core.gate.complete(Unit)
        phone.stop()
    }

    /** The devices whose drivers throw, by name. */
    private val throwing = listOf(setOf("audio"), setOf("camera"), setOf("audio", "camera"))

    private fun Set<String>.act(device: String, log: CopyOnWriteArrayList<String>): () -> Unit = {
        log += device
        if (device in this) throw IllegalStateException("the $device driver failed")
    }

    /** Runs [body] with what the SDK logs of its devices. */
    private suspend fun logged(body: suspend (CopyOnWriteArrayList<String>) -> Unit) {
        val told = CopyOnWriteArrayList<String>()
        val logger = java.util.logging.Logger.getLogger("WiseSip")
        val handler = object : java.util.logging.Handler() {
            override fun publish(record: java.util.logging.LogRecord) {
                told += record.message + ": " + record.thrown?.message
            }
            override fun flush() = Unit
            override fun close() = Unit
        }
        logger.addHandler(handler)
        logger.useParentHandlers = false
        try {
            body(told)
        } finally {
            logger.useParentHandlers = true
            logger.removeHandler(handler)
        }
    }

    @Test
    fun aDeviceThatThrowsWhenItClosesIsLoggedAndKeepsNeitherTheOtherDeviceOpenNorFailsWhatEnded() {
        for (bad in throwing) {
            for ((name, end) in ends + ("a stop" to { rig, _ -> rig.accounts.close() })) {
                within {
                    logged { told ->
                        val tried = CopyOnWriteArrayList<String>()
                        val rig = Rig(Acts(closeAudio = bad.act("audio", tried), closeCamera = bad.act("camera", tried)))
                        rig.active(a, video = true)
                        val scope = CoroutineScope(Dispatchers.Default)
                        end(rig, scope)
                        awaitTrue("both closes at $name with $bad: $tried") { tried.sorted() == listOf("audio", "camera") }
                        rig.cores.values.forEach { it.gate.complete(Unit) }
                        val results = listOf(
                            runCatching { rig.accounts.remove(a) }, runCatching { rig.accounts.stop() }, runCatching { rig.accounts.stop() },
                        )
                        assertEquals("$name with $bad", listOf(null, null, null), results.map { it.exceptionOrNull() })
                        assertEquals(listOf("stop"), rig.bridge.commands.filter { it == "stop" })
                        assertEquals("$name: $told", bad.size, told.size)
                        for (device in bad) assertTrue("$told", told.any { "the $device driver failed" in it })
                        scope.cancel()
                    }
                }
            }
        }
    }

    @Test
    fun aRemovalAndAStopAreNotFailedByADeviceThatThrows() {
        for (bad in throwing) {
            for (removing in listOf(true, false)) {
                within {
                    logged {
                        val rig = Rig(Acts(closeAudio = bad.act("audio", CopyOnWriteArrayList()), closeCamera = bad.act("camera", CopyOnWriteArrayList())))
                        rig.active(a, video = true)
                        rig.cores.values.forEach { it.gate.complete(Unit) }
                        if (removing) rig.accounts.remove(a)
                        rig.accounts.stop()
                        rig.accounts.stop() // gives the result of the first
                    }
                }
            }
        }
    }

    @Test
    fun aRefusedStopThatIsTriedAgainIsNotFailedByADeviceThatThrew() = within {
        logged {
            val rig = Rig(Acts(closeAudio = throwing[0].act("audio", CopyOnWriteArrayList())))
            rig.active(a, video = true)
            rig.cores.values.forEach { it.gate.complete(Unit) }
            rig.bridge.refuseWith = PhoneError.WrongState
            assertEquals(PhoneError.WrongState, (runCatching { rig.accounts.stop() }.exceptionOrNull() as PhoneException).error)
            rig.bridge.refuseWith = null
            rig.accounts.stop()
        }
    }

    @Test
    fun aDeviceThatThrowsWhenItOpensIsClosedAndTheOtherOneStillFollowsTheCalls() {
        for (bad in throwing) {
            for (plain in listOf(false, true)) {
                within {
                    logged { told ->
                        val opened = CopyOnWriteArrayList<String>()
                        val closed = CopyOnWriteArrayList<String>()
                        val acts = Acts(
                            closeAudio = { closed += "audio" }, closeCamera = { closed += "camera" },
                            openAudio = bad.act("audio", opened), openCamera = bad.act("camera", opened),
                        )
                        val log = Log()
                        val core = HeldCore(FakeCore(), "plain", log)
                        val phone = if (plain) plainPhone(core, log, acts) else null
                        val rig = if (plain) null else Rig(acts)
                        val inner = if (plain) core.inner else rig!!.cores.getValue(a).inner
                        inner.send(snapshot(id = 1, state = CallState.Active, video = true, answered = true))
                        // The audio is tried without its microphone too, and closed after each time that it threw.
                        val tries = listOf("audio", "audio", "camera").drop(if ("audio" in bad) 0 else 1)
                        val closes = bad.sorted().flatMap { if (it == "audio") listOf(it, it) else listOf(it) }
                        awaitTrue("all opens with $bad (plain: $plain): $opened") { opened.sorted() == tries }
                        awaitTrue("the closes of what failed to open: $closed") { closed.sorted() == closes }
                        val call = (phone ?: rig!!.phone(a)).calls.value.single()
                        call.hangUp()
                        awaitTrue("all closed (plain: $plain): $closed") { closed.distinct().sorted() == listOf("audio", "camera") }
                        assertEquals("$told", closes.size, told.size)
                        core.gate.complete(Unit)
                        phone?.stop()
                        rig?.finish()
                        assertEquals((closes + (setOf("audio", "camera") - bad)).sorted(), closed.sorted())
                    }
                }
            }
        }
    }

    @Test
    fun thePlainPhonesDevicesThatThrowWhenTheyCloseAreLoggedAndEachIsTried() {
        for (bad in throwing) {
            for (hangUp in listOf(false, true)) {
                within {
                    logged { told ->
                        val log = Log()
                        val tried = CopyOnWriteArrayList<String>()
                        val core = HeldCore(FakeCore(), "plain", log)
                        val phone = plainPhone(core, log, Acts(closeAudio = bad.act("audio", tried), closeCamera = bad.act("camera", tried)))
                        core.inner.send(snapshot(id = 1, state = CallState.Active, video = true, answered = true))
                        awaitTrue("the devices") { log.lines.containsAll(listOf("audio start", "camera start")) }
                        if (hangUp) phone.calls.value.single().hangUp() else phone.close()
                        awaitTrue("both closes with $bad, hang-up: $hangUp: $tried") { tried.sorted() == listOf("audio", "camera") }
                        core.gate.complete(Unit)
                        phone.stop()
                        assertEquals("$told", bad.size, told.size)
                    }
                }
            }
        }
    }

    @Test
    fun aStopWaitsForASlowDeviceBeforeItAsksThePhones() = within {
        val rig = Rig(Acts(closeAudio = { Thread.sleep(400) }, closeCamera = { Thread.sleep(200) }))
        rig.active(a, video = true)
        rig.cores.values.forEach { it.gate.complete(Unit) }
        rig.accounts.stop()
        val order = rig.log.lines.filter { it.endsWith("stop") || it.startsWith("asked") }
        assertEquals("$order", listOf("audio stop", "camera stop", "service stop"), order.take(3).sorted())
        assertEquals(listOf("asked 2001", "asked 2003"), order.drop(3).sorted())
    }

    @Test
    fun aDeviceThatNeverClosesStopsNeitherTheOtherDeviceNorAPhoneNorARemovalNorAStop() {
        for (stuck in listOf("audio", "camera")) {
            for (removing in listOf(false, true)) {
                within {
                    logged { told ->
                        val release = CountDownLatch(1)
                        val stay = { release.await(20, TimeUnit.SECONDS); Unit }
                        val rig = Rig(if (stuck == "audio") Acts(closeAudio = stay) else Acts(closeCamera = stay))
                        val call = rig.active(a, video = true)
                        rig.cores.values.forEach { it.gate.complete(Unit) }
                        val ending = async { runCatching { withTimeout(6_000) { if (removing) rig.accounts.remove(a) else rig.accounts.stop() } } }
                        val other = if (stuck == "audio") "camera stop" else "audio stop"
                        awaitTrue("$other beside a stuck $stuck") { other in rig.log.lines }
                        awaitTrue("the phone to be asked beside a stuck $stuck: ${rig.log.lines}") { "asked 2001" in rig.log.lines }
                        awaitTrue("the end of the call") { call.state.value is CallState.Ended }
                        assertEquals("stuck $stuck, removing: $removing", null, ending.await().exceptionOrNull())
                        assertTrue("$told", told.any { "1000 ms" in it })
                        release.countDown()
                        rig.finish()
                    }
                }
            }
        }
    }

    @Test
    fun theListIsEmptyWhenCloseReturnsHoweverSlowTheDevicesAre() = within {
        val rig = Rig(Acts(closeAudio = { Thread.sleep(600) }))
        rig.active(a, video = true)
        rig.accounts.close()
        assertEquals(emptyList<Account>(), rig.accounts.list.value)
        assertEquals(emptyList<Phone>(), rig.accounts.phones.value)
        rig.finish()
    }

    @Test
    fun aDeviceThatIsSlowHoldsUpNeitherTheCallerNorThePhonesEvents() {
        for (plain in listOf(false, true)) {
            within {
                val release = CountDownLatch(1)
                val acts = Acts(closeAudio = { release.await(10, TimeUnit.SECONDS) }, closeCamera = { release.await(10, TimeUnit.SECONDS) })
                val log = Log()
                val core = HeldCore(FakeCore(), "plain", log)
                val rig = if (plain) null else Rig(acts)
                val phone = rig?.phone(a) ?: plainPhone(core, log, acts)
                val inner = (rig?.cores?.getValue(a) ?: core).inner
                inner.send(snapshot(id = 1, state = CallState.Active, video = true, answered = true))
                val lines = rig?.log ?: log
                awaitTrue("the devices") { lines.lines.containsAll(listOf("audio start", "camera start")) }
                val call = phone.calls.value.single()
                val callers = listOf<Pair<String, () -> Unit>>(
                    "the camera's switch" to { phone.isCameraEnabled = false },
                    "a hang-up" to { call.hangUp() },
                    "the phone's close" to { phone.close() },
                )
                for ((name, action) in callers) {
                    val caller = thread(isDaemon = true) { action() }
                    caller.join(1_000)
                    val waited = caller.isAlive
                    if (waited) release.countDown()
                    assertTrue("$name waited for a device (plain: $plain)", !waited)
                }
                inner.send(snapshot(id = 1, state = CallState.Ended(end(CallEndKind.LocalHangup)), video = true, answered = true))
                val told = runCatching { awaitTrue("the end of the call (plain: $plain)") { call.state.value is CallState.Ended && phone.calls.value.isEmpty() } }
                release.countDown()
                told.getOrThrow()
                core.gate.complete(Unit)
                if (plain) phone.stop()
                rig?.finish()
            }
        }
    }

    @Test
    fun aPictureThatIsBeingPushedHoldsUpNoModeAndNoRouting() = within {
        val rig = Rig()
        val call = rig.active(a, video = true)
        rig.active(b, video = true)
        val inside = CountDownLatch(1)
        val release = CountDownLatch(1)
        rig.cores.getValue(a).onPicture = {
            inside.countDown()
            release.await(10, TimeUnit.SECONDS)
        }
        val pushing = thread(isDaemon = true) { rig.picture() }
        assertTrue(inside.await(5, TimeUnit.SECONDS))
        val others = listOf<Pair<String, () -> Unit>>(
            "on_mode" to { rig.bridge.emitMode(100L, 2) },
            "a routing command" to { rig.accounts.focus(call) },
            "a hang-up" to { call.hangUp() },
        )
        val waited = others.filter { (_, action) -> thread(isDaemon = true) { action() }.let { it.join(1_000); it.isAlive } }
        release.countDown()
        pushing.join(5_000)
        assertEquals("waited for the picture", emptyList<String>(), waited.map { it.first })
        rig.finish()
    }

    /** Random changes from several threads at once. `WISESIP_DEVICE_ROUNDS` sets the rounds (30 without it). */
    @Test
    fun whateverRacesTheDevicesEndClosedAndAtMostThePictureInHandFollowsAnEnd() {
        val rounds = System.getenv("WISESIP_DEVICE_ROUNDS")?.toInt() ?: 30
        var pictures = 0
        var opened = 0
        repeat(rounds) { round ->
            within {
                val random = java.util.Random(round.toLong())
                val rig = Rig(Acts(closeAudio = { Thread.sleep(1) }, openCamera = { Thread.sleep(1) }))
                rig.cores.values.forEach { it.gate.complete(Unit) }
                // Set when what ends a phone's pictures has returned; read as a picture arrives.
                val over = ConcurrentHashMap<String, Boolean>()
                val late = CopyOnWriteArrayList<String>()
                for ((account, core) in rig.cores) {
                    core.onPicture = {
                        if (over.containsKey(account.user)) late += account.user else if (over.containsKey("all")) late += "all"
                    }
                }
                rig.cores.values.forEach { it.inner.send(snapshot(id = 1, state = CallState.Active, video = true, answered = true)) }
                awaitTrue("a device") { "start" in rig.log.of("camera ") }
                val done = AtomicBoolean()
                val camera = thread(isDaemon = true) { while (!done.get()) { rig.picture(); Thread.yield() } }
                val seeds = List(3) { random.nextLong() }
                val ended = random.nextInt(3)
                val threads = seeds.map { seed ->
                    thread(isDaemon = true) {
                        val own = java.util.Random(seed)
                        repeat(12) {
                            val account = if (own.nextBoolean()) a else b
                            val inner = rig.cores.getValue(account).inner
                            when (own.nextInt(5)) {
                                0 -> rig.phone(account).isCameraEnabled = own.nextBoolean()
                                1 -> inner.send(snapshot(id = 1, state = CallState.Active, video = own.nextBoolean(), answered = true))
                                2 -> inner.send(snapshot(id = 1, state = CallState.Active, video = true, held = own.nextBoolean(), answered = true))
                                3 -> if (it > 8) rig.phone(account).calls.value.firstOrNull()?.hangUp()
                                else -> Thread.sleep(0, own.nextInt(300_000))
                            }
                        }
                    }
                }
                when (ended) {
                    0 -> rig.accounts.remove(a).also { over[a.user] = true }
                    1 -> rig.phone(a).close().also { over[a.user] = true }
                    else -> Unit
                }
                Thread.sleep(0, random.nextInt(900_000))
                rig.accounts.close()
                over["all"] = true
                threads.forEach { it.join(10_000) }
                rig.accounts.stop()
                done.set(true)
                camera.join(10_000)
                assertTrue("round $round: a thread is stuck", threads.none { it.isAlive } && !camera.isAlive)
                // One thread gives the pictures, so it had one in hand at each end.
                assertEquals("round $round (end $ended): pictures after it", late.distinct(), late.toList())
                for (device in listOf("audio ", "camera ")) {
                    val log = rig.log.of(device)
                    assertEquals("round $round: $device$log", List(log.size) { if (it % 2 == 0) "start" else "stop" }, log)
                    assertEquals("round $round: $device is open: $log", 0, log.size % 2)
                    opened += log.size / 2
                }
                pictures += rig.log.of("picture ").size
            }
        }
        println("DEVICES rounds=$rounds pictures=$pictures opened=$opened")
        assertTrue("nothing raced", pictures > 0 && opened > rounds)
    }

    @Test
    fun aCameraThatIsAlwaysReadyDoesNotKeepOutWhoWaitsForThePictures() = within {
        val rig = Rig()
        rig.active(a, video = true)
        rig.active(b, video = true)
        rig.cores.values.forEach { it.onPicture = { Thread.sleep(5) } }
        val done = AtomicBoolean()
        val camera = thread(isDaemon = true) { while (!done.get()) rig.picture() }
        val waits = (1..40).map {
            val from = System.nanoTime()
            // b's: a keeps the camera open, and so always ready.
            rig.phone(b).isCameraEnabled = it % 2 == 0
            ((System.nanoTime() - from) / 1_000_000).also { delay(3) }
        }
        done.set(true)
        camera.join(5_000)
        assertTrue("ms waited for pictures of 5 ms: ${waits.sortedDescending()}", waits.sortedDescending()[1] < 60)
        rig.finish()
    }

    /** What a phone that was not asked for yet, or has been commanded since, gets of a picture that waited meanwhile. */
    @Test
    fun aPictureThatWaitedIsCheckedAgainForAPhoneThatBeganToBeSeenMeanwhile() {
        val off: suspend (Rig) -> Unit = { it.active(b, video = true); it.phone(b).isCameraEnabled = false }
        val on: suspend (Rig) -> Unit = { it.active(b, video = true) }
        val held: suspend (Rig) -> Unit = { rig ->
            val call = rig.active(b, video = true)
            rig.cores.getValue(b).inner.send(snapshot(id = 1, state = CallState.Active, video = true, held = true, answered = true))
            awaitTrue("the hold") { call.isOnHold.value }
        }
        fun Rig.send(id: Long) = cores.getValue(b).inner.send(snapshot(id = id, state = CallState.Active, video = true, answered = true))
        suspend fun Rig.sees(id: Long) = awaitTrue("call $id") { phone(b).calls.value.any { it.id == id && it.getsPictures } }
        class Case(val name: String, val dropped: Boolean, val before: suspend (Rig) -> Unit, val command: suspend (Rig) -> Unit)
        val cases = listOf(
            Case("the switch-on", true, off) { it.phone(b).isCameraEnabled = true },
            Case("off and on", true, on) { it.phone(b).isCameraEnabled = false; it.phone(b).isCameraEnabled = true },
            Case("the call's start", true, {}) { it.send(1); it.sees(1) },
            Case("video in an audio call", true, { it.active(b, video = false); Unit }) { it.send(1); it.sees(1) },
            Case("a resume", true, held) { it.phone(b).calls.value.single().resume() },
            Case("a focus", true, held) { it.accounts.focus(it.phone(b).calls.value.single()) },
            Case("a split", true, held) { it.accounts.split(it.phone(b).calls.value.single()) },
            Case("a merge", true, held) { rig -> rig.accounts.merge(rig.phones.map { it.calls.value.single() }) },
            Case("a focus on a call that is not held", false, on) { it.accounts.focus(it.phone(b).calls.value.single()) },
            Case("a second call beside one that gets pictures", false, on) { it.send(2); it.sees(2) },
            Case("nothing", false, on) {},
        )
        for (case in cases) {
            within {
                val rig = Rig()
                rig.active(a, video = true)
                case.before(rig)
                val pictures = whileAPictureIsPushed(rig) { case.command(rig) }
                assertEquals(case.name, listOfNotNull("2001", "2003".takeIf { !case.dropped }), pictures)
                assertEquals("the next picture after ${case.name}", listOf("2001", "2003"), rig.pictured())
                rig.finish()
            }
        }
    }

    /** None of these waits for the picture that is being pushed to another phone, and none is pushed after them. */
    @Test
    fun anEndAPhonesCloseAndTheCamerasSwitchWaitForNoPictureAndNoneThatWaitedFollowsThem() {
        val actions = mapOf<String, suspend (Rig) -> Unit>(
            "the camera's switch" to { it.phone(b).isCameraEnabled = false },
            "the phone's close" to { it.phone(b).close() },
            "close" to { it.accounts.close() },
            "a hang-up" to { it.phone(b).calls.value.single().hangUp() },
            "the end of the call" to { rig ->
                rig.cores.getValue(b).inner.send(
                    snapshot(id = 1, state = CallState.Ended(end(CallEndKind.RemoteHangup)), video = true, answered = true),
                )
                awaitTrue("the end") { rig.phone(b).calls.value.isEmpty() }
            },
        )
        for ((name, action) in actions) {
            within {
                val rig = Rig()
                rig.active(a, video = true)
                rig.active(b, video = true)
                assertEquals(name, listOf("2001"), whileAPictureIsPushed(rig) { action(rig) })
                assertEquals(name, if (name == "close") emptyList() else listOf("2001"), rig.pictured())
                rig.finish()
            }
        }
    }

    /**
     * How long the audio of a new call takes to open, in ms (5000: it has not), on an Accounts and on a phone of its
     * own. Nothing is stopped here, as the stop of the fake phones needs a thread of Dispatchers.IO; [after] does it.
     */
    private suspend fun timesToOpen(after: MutableList<suspend () -> Unit>): List<Long> = listOf(true, false).map { shared ->
        val opened = CompletableDeferred<Long>()
        val acts = Acts(openAudio = { opened.complete(System.nanoTime()) })
        val log = Log()
        val core = HeldCore(FakeCore(), "new", log)
        core.gate.complete(Unit)
        val rig = if (shared) Rig(acts) else null
        val phone = if (shared) null else plainPhone(core, log, acts)
        after += { rig?.finish() }
        after += { phone?.stop() }
        val from = System.nanoTime()
        (rig?.cores?.getValue(a) ?: core).inner.send(snapshot(id = 1, state = CallState.Active, answered = true))
        kotlinx.coroutines.withTimeoutOrNull(5_000) { (opened.await() - from) / 1_000_000 } ?: 5_000L
    }

    @Test
    fun theDevicesOpenAtOnceHoweverManyThreadsOfDispatchersIoTheAppKeepsBusy() = within {
        val release = CountDownLatch(1)
        val app = CoroutineScope(Dispatchers.IO)
        // All of Dispatchers.IO (64 threads, or one for each processor), and more that wait for one.
        val threads = maxOf(64, Runtime.getRuntime().availableProcessors())
        val busy = CountDownLatch(threads)
        repeat(threads + 16) { app.launch { busy.countDown(); release.await(20, TimeUnit.SECONDS) } }
        assertTrue(busy.await(5, TimeUnit.SECONDS))
        val after = ArrayList<suspend () -> Unit>()
        val took = timesToOpen(after)
        val stillBusy = release.count == 1L && threads - 1 < app.coroutineContext[kotlinx.coroutines.Job]!!.children.count()
        release.countDown()
        after.forEach { it() }
        app.cancel()
        assertTrue("the threads were free again: this shows nothing", stillBusy)
        assertTrue("ms to open the audio (Accounts, plain phone): $took", took.all { it < 1_000 })
    }

    @Test
    fun devicesThatHangKeepNoOtherPhonesDevicesFromOpeningHoweverManyTheyAre() = within {
        logged {
            val release = CountDownLatch(1)
            val hanging = AtomicInteger()
            val hang = { hanging.incrementAndGet(); release.await(20, TimeUnit.SECONDS); Unit }
            val count = 40 // phones, with two devices each: more than Dispatchers.IO has threads
            val phones = List(count) {
                val core = HeldCore(FakeCore(), "hung", Log())
                core.inner.send(snapshot(id = 1, state = CallState.Active, video = true, answered = true))
                plainPhone(core, Log(), Acts(openAudio = hang, openCamera = hang))
            }
            val all = runCatching { awaitTrue("every device to hang") { hanging.get() == 2 * count } }
            val tried = hanging.get()
            val after = ArrayList<suspend () -> Unit>()
            val took = timesToOpen(after)
            release.countDown()
            after.forEach { it() }
            phones.forEach { it.close() }
            assertTrue("only $tried of ${2 * count} devices were tried", all.isSuccess)
            assertTrue("ms to open the audio (Accounts, plain phone): $took", took.all { it < 1_000 })
        }
    }

    @Test
    fun aCallThatStartsWhileTheAudioOfTheOneBeforeFailsSlowlyIsHeard() = within {
        logged {
            for (shared in listOf(true, false)) {
                val inside = CountDownLatch(1)
                val release = CountDownLatch(1)
                val broken = AtomicBoolean(true)
                val opened = AtomicInteger()
                val acts = Acts(openAudio = {
                    inside.countDown()
                    release.await(10, TimeUnit.SECONDS)
                    if (broken.get()) {
                        if (opened.incrementAndGet() == 2) broken.set(false) // with the microphone, and without
                        throw IllegalStateException("busy")
                    }
                })
                val log = Log()
                val core = HeldCore(FakeCore(), "plain", log)
                val rig = if (shared) Rig(acts) else null
                val phone = rig?.phone(a) ?: plainPhone(core, log, acts)
                val inner = (rig?.cores?.getValue(a) ?: core).inner
                inner.send(snapshot(id = 1, state = CallState.Active, answered = true))
                assertTrue(inside.await(5, TimeUnit.SECONDS))
                inner.send(snapshot(id = 1, state = CallState.Ended(end(CallEndKind.RemoteHangup)), answered = true))
                inner.send(snapshot(id = 2, state = CallState.Active, answered = true))
                awaitTrue("the next call") { phone.calls.value.singleOrNull()?.id == 2L }
                release.countDown()
                val lines = rig?.log ?: log
                // Both tries of the first call are closed, and the one of the next call is open.
                awaitTrue("the next call's audio (Accounts: $shared): ${lines.lines}") {
                    lines.of("audio ") == listOf("start", "stop", "start", "stop", "start")
                }
                core.gate.complete(Unit)
                if (!shared) phone.stop()
                rig?.finish()
            }
        }
    }

    /** The first call's audio never opens; a second one, on the same phone or another account, is a new reason to try. */
    @Test
    fun aNewCallBesideOneWhoseAudioCouldNotOpenIsTried() = within {
        logged {
            for (shared in listOf(true, false)) {
                val broken = AtomicBoolean(true)
                val acts = Acts(openAudio = { if (broken.get()) throw IllegalStateException("busy") })
                val log = Log()
                val core = HeldCore(FakeCore(), "plain", log)
                val rig = if (shared) Rig(acts) else null
                val phone = if (shared) null else plainPhone(core, log, acts)
                val lines = rig?.log ?: log
                val inner = (rig?.cores?.getValue(a) ?: core).inner
                inner.send(snapshot(id = 1, state = CallState.Active, answered = true))
                awaitTrue("the failed opens: ${lines.lines}") { lines.of("audio ") == listOf("start", "stop", "start", "stop") }
                broken.set(false)
                inner.send(snapshot(id = 1, state = CallState.Active, held = true, answered = true))
                delay(100)
                assertEquals("a hold is not a new call", 4, lines.of("audio ").size)
                (rig?.cores?.getValue(b)?.inner ?: inner).send(snapshot(id = 2, state = CallState.Active, answered = true))
                awaitTrue("the new call's audio (Accounts: $shared): ${lines.lines}") { lines.of("audio ").drop(4) == listOf("start") }
                core.gate.complete(Unit)
                phone?.stop()
                rig?.finish()
            }
        }
    }

    /** What :wisesip-ui shows a preview by. */
    @Test
    fun aPhonesCameraIsItsOwnOrThatOfItsAccountsAndItsSwitchIsAFlow() = within {
        val rig = Rig()
        assertTrue(rig.phone(a).camera is Camera)
        assertTrue("one for all accounts", rig.phone(a).camera === rig.phone(b).camera)
        val core = HeldCore(FakeCore(), "plain", Log())
        val phone = plainPhone(core, Log())
        assertTrue(phone.camera is Camera && phone.camera !== rig.phone(a).camera)
        assertEquals(null, Phone(MediaOptions.Custom, null, FakeCore(), Dispatchers.Default).camera)
        for (each in listOf(phone, rig.phone(a))) {
            assertEquals(true, each.cameraEnabled.value)
            each.isCameraEnabled = false
            assertEquals(listOf(false, false), listOf(each.cameraEnabled.value, each.isCameraEnabled))
        }
        assertEquals("another phone's", true, rig.phone(b).cameraEnabled.value)
        core.gate.complete(Unit)
        phone.stop()
        rig.finish()
    }

    @Test
    fun aDeviceThatIsWantedAgainWaitsForItsOwnClose() = within {
        val closing = CountDownLatch(1)
        val log = Log()
        val core = HeldCore(FakeCore(), "plain", log)
        val phone = plainPhone(core, log, Acts(closeAudio = { closing.await(5, TimeUnit.SECONDS) }))
        core.inner.send(snapshot(id = 1, state = CallState.Active, answered = true))
        awaitTrue("the first open") { log.of("audio ") == listOf("start") }
        core.inner.send(snapshot(id = 1, state = CallState.Ended(end(CallEndKind.RemoteHangup)), answered = true))
        core.inner.send(snapshot(id = 2, state = CallState.Active, answered = true))
        awaitTrue("the next call") { phone.calls.value.singleOrNull()?.id == 2L }
        delay(100)
        assertEquals(listOf("start"), log.of("audio "))
        closing.countDown()
        // Wanted all the time, as far as the pass after the close sees; or closed and opened again, in this order.
        awaitTrue("the audio of the next call: ${log.lines}") { log.of("audio ").size % 2 == 1 }
        delay(50)
        assertTrue("${log.lines}", log.of("audio ") in listOf(listOf("start"), listOf("start", "stop", "start")))
        core.gate.complete(Unit)
        phone.stop()
    }
}
