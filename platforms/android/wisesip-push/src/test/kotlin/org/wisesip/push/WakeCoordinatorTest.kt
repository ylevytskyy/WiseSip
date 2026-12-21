package org.wisesip.push

import java.nio.ByteBuffer
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.wisesip.Account
import org.wisesip.CallState
import org.wisesip.CallStats
import org.wisesip.Direction
import org.wisesip.MediaOptions
import org.wisesip.Phone
import org.wisesip.Registration
import org.wisesip.internal.CallSnapshot
import org.wisesip.internal.CoreBridge
import org.wisesip.internal.CoreEvent

/** A [CoreBridge] a test drives by hand. */
internal class FakeCore : CoreBridge {
    private val channel = Channel<CoreEvent>(Channel.UNLIMITED)
    private val stopped = CompletableDeferred<Unit>()
    override val events: Flow<CoreEvent> = channel.receiveAsFlow()
    override var onAudio: ((call: Long, samples: ShortArray, sampleRate: Int) -> Unit)? = null
    val commands = CopyOnWriteArrayList<String>()

    fun send(event: CoreEvent) {
        channel.trySend(event)
    }

    override fun dial(target: String, video: Boolean): Long = 1L.also { commands += "dial $target" }
    override fun answer(call: Long, video: Boolean) { commands += "answer $call" }
    override fun decline(call: Long) { commands += "decline $call" }
    override fun hangUp(call: Long) { commands += "hangUp $call" }
    override fun hold(call: Long) = Unit
    override fun resume(call: Long) = Unit
    override fun sendDtmf(call: Long, digits: String) = Unit
    override fun setMuted(muted: Boolean) = Unit
    override fun setCameraEnabled(enabled: Boolean) = Unit
    override fun setInputs(audio: Int, video: Int) = Unit
    override suspend fun stats(call: Long): CallStats? = null
    override fun pushAudio(samples: ShortArray, frames: Int, sampleRate: Int, channels: Int) = Unit
    override fun pushVideo(
        format: Int, width: Int, height: Int, rotation: Int,
        plane0: ByteBuffer, stride0: Int, plane1: ByteBuffer?, stride1: Int, plane2: ByteBuffer?, stride2: Int,
    ) = Unit

    /** How many stops find no thread; the phone runs on after each. */
    @Volatile
    var stopsThatFail = 0
    val isRunning: Boolean get() = !stopped.isCompleted

    /** While set, a stop takes until it completes. */
    @Volatile
    var stopGate: CompletableDeferred<Unit>? = null

    /** A stop waits at [stopGate]. */
    @Volatile
    var isInStop = false

    /** Runs at each try to stop the phone while it runs. */
    @Volatile
    var onStopTry: () -> Unit = {}

    override fun requestStop() {
        if (isRunning) onStopTry()
        if (isRunning && stopsThatFail > 0) {
            stopsThatFail--
            throw IllegalStateException("no thread for the stop of the phone")
        }
        if (stopped.complete(Unit)) {
            commands += "stop"
            channel.trySend(CoreEvent.Stopped)
            channel.close()
        }
    }

    override suspend fun stop() {
        isInStop = true
        stopGate?.await()
        isInStop = false
        requestStop()
        stopped.await()
    }
}

internal fun incoming(sipCallId: String, id: Long = 1) = CallSnapshot(
    id, Direction.Incoming, CallState.Incoming, true, false, false, false, "sip:1047@pbx", sipCallId,
)

internal class MemoryStore(var value: StoredSignIn? = null) : AccountStore {
    /** A save that fails: the Keystore's before anything is written; that of the file leaves the new value in memory. */
    var beforeSave: () -> Unit = {}
    var afterSave: () -> Unit = {}

    override fun load() = value
    override fun save(value: StoredSignIn) {
        beforeSave()
        this.value = value
        afterSave()
    }
    override fun clear() { value = null }
}

/** Everything the engine and the coordinator touch, in one ordered log. */
@OptIn(ExperimentalCoroutinesApi::class)
internal class Fixture(
    val test: TestScope,
    signedIn: Boolean = true,
    gatewayUrl: String = "https://gateway.example",
    val log: MutableList<String> = CopyOnWriteArrayList(),
    lock: Mutex = Mutex(),
) {
    val cores = ArrayList<FakeCore>()
    val accounts = ArrayList<Account>()

    /** What [IncomingCallUiConfig]'s notifier would show: the SIP Call-ID of each call the phone reports. */
    val shown = CopyOnWriteArrayList<String>()
    val store = MemoryStore(
        if (signedIn) StoredSignIn(Account("1045", "pw", "pbx.example", 5070, outboundProxy = "gw.example:5090"), "dev-1", "s3cret") else null,
    )
    val phoneState = MutableStateFlow<Phone?>(null)

    /** How the phones that start from now on register, and whether their UI can be turned on. */
    var registration: Registration = Registration.Registered(120)
    var uiFails = false
    var onStart: (FakeCore) -> Unit = {}
    var token: suspend () -> String = { "fake-token" }

    /** The most phones that ran at once, and how many have their UI on. */
    var mostRunning = 0
    var uisOn = 0
    var lastPhone: Phone? = null

    val phones = PhoneFactory { account ->
        log += "phone.start"
        accounts += account
        val core = FakeCore().also { cores += it }
        core.send(CoreEvent.RegistrationChanged(registration))
        onStart(core)
        mostRunning = maxOf(mostRunning, cores.count { it.isRunning })
        Phone(MediaOptions.Custom, null, core, StandardTestDispatcher(test.testScheduler)).also { lastPhone = it }
    }

    val ui = IncomingUi { phone ->
        log += "ui.enable"
        if (uiFails) throw IllegalArgumentException("no UI")
        uisOn++
        val job = test.backgroundScope.launch {
            phone.calls.collect { calls -> calls.forEach { if (it.sipCallId !in shown) shown += it.sipCallId } }
        }
        AutoCloseable {
            job.cancel()
            uisOn--
        }
    }

    val engine = PushEngine(
        gateway = GatewayClient(gatewayUrl, debuggable = true),
        store = store,
        tokens = { token() },
        phones = phones,
        ui = ui,
        phoneState = phoneState,
        scope = test.backgroundScope,
        lock = lock,
    )

    val service = object : ConnectingService {
        override fun start(callId: String, caller: String) { log += "service.start $callId" }
        override fun stop() { log += "service.stop" }
    }

    val coordinator = WakeCoordinator(engine, service, test.backgroundScope)
}

internal fun push(callId: String) = WakePush(callId, "1047", "Lena", true)

@OptIn(ExperimentalCoroutinesApi::class)
class WakeCoordinatorTest {
    @Test
    fun theCallServiceStartsBeforeThePhoneRegistersAndTheCallReachesTheNotifier() = runTest {
        val f = Fixture(this)
        assertTrue(f.coordinator.onPush(push("call-1@gw")))
        runCurrent()
        val order = f.log.filter { it == "phone.start" || it.startsWith("service.start") }
        assertEquals(listOf("service.start call-1@gw", "phone.start"), order)
        assertEquals("nothing is shown before the INVITE", emptyList<String>(), f.shown.toList())

        f.cores.single().send(CoreEvent.CallChanged(incoming("call-1@gw")))
        runCurrent()
        assertEquals(listOf("call-1@gw"), f.shown.toList())
    }

    @Test
    fun withNoCallForTenSecondsTheServiceStops() = runTest {
        val f = Fixture(this)
        f.coordinator.onPush(push("call-2@gw"))
        runCurrent()
        advanceTimeBy(9_900)
        runCurrent()
        assertFalse("not yet", f.log.contains("service.stop"))
        advanceTimeBy(200)
        runCurrent()
        assertEquals(1, f.log.count { it == "service.stop" })
    }

    @Test
    fun theSamePushTwiceChangesNothing() = runTest {
        val f = Fixture(this)
        assertTrue(f.coordinator.onPush(push("call-3@gw")))
        runCurrent()
        val before = f.log.toList()
        assertFalse(f.coordinator.onPush(push("call-3@gw")))
        runCurrent()
        assertEquals(before, f.log.toList())
        assertEquals(1, f.cores.size)
    }

    @Test
    fun aPushWithNobodySignedInStartsNoPhoneAndTheServiceStops() = runTest {
        val f = Fixture(this, signedIn = false)
        f.coordinator.onPush(push("call-4@gw"))
        runCurrent()
        assertEquals(listOf("service.start call-4@gw", "service.stop"), f.log.toList())
    }
}
