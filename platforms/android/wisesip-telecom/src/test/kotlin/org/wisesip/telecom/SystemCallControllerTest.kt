package org.wisesip.telecom

import java.nio.ByteBuffer
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import org.wisesip.CallEnd
import org.wisesip.CallEndKind
import org.wisesip.CallState
import org.wisesip.CallStats
import org.wisesip.Direction
import org.wisesip.MediaOptions
import org.wisesip.Phone
import org.wisesip.PhoneError
import org.wisesip.PhoneException
import org.wisesip.internal.CallSnapshot
import org.wisesip.internal.CoreBridge
import org.wisesip.internal.CoreEvent
import org.wisesip.media.AudioOutput

/** A [CoreBridge] a test drives by hand: every command is recorded, and [refuseWith] makes commands throw. */
private class FakeCore : CoreBridge {
    private val channel = Channel<CoreEvent>(Channel.UNLIMITED)
    override val events: Flow<CoreEvent> = channel.receiveAsFlow()
    override var onAudio: ((call: Long, samples: ShortArray, sampleRate: Int) -> Unit)? = null
    val commands = CopyOnWriteArrayList<String>()

    @Volatile
    var refuseWith: PhoneError? = null

    fun send(call: CallSnapshot) {
        channel.trySend(CoreEvent.CallChanged(call))
    }

    private fun record(command: String) {
        commands += command
        refuseWith?.let { throw PhoneException(it) }
    }

    override fun dial(target: String, video: Boolean): Long = 1L.also { record("dial $target $video") }
    override fun answer(call: Long, video: Boolean) = record("answer $call $video")
    override fun decline(call: Long) = record("decline $call")
    override fun hangUp(call: Long) = record("hangUp $call")
    override fun hold(call: Long) = record("hold $call")
    override fun resume(call: Long) = record("resume $call")
    override fun sendDtmf(call: Long, digits: String) = record("dtmf $call $digits")
    override fun setMuted(muted: Boolean) = record("setMuted $muted")
    override fun setCameraEnabled(enabled: Boolean) = record("setCameraEnabled $enabled")
    override fun setInputs(audio: Int, video: Int) = record("setInputs $audio $video")
    override suspend fun stats(call: Long): CallStats? = null
    override fun pushAudio(samples: ShortArray, frames: Int, sampleRate: Int, channels: Int) = Unit
    override fun pushVideo(
        format: Int, width: Int, height: Int, rotation: Int,
        plane0: ByteBuffer, stride0: Int, plane1: ByteBuffer?, stride1: Int, plane2: ByteBuffer?, stride2: Int,
    ) = Unit

    override fun requestStop() = Unit
    override suspend fun stop() = Unit
}

private class FakeControl : SystemCallControl {
    val reports = CopyOnWriteArrayList<String>()
    val routes = MutableSharedFlow<AudioRoute>(replay = 1)
    override val route: Flow<AudioRoute> = routes
    override suspend fun answer(video: Boolean) { reports += "answer $video" }
    override suspend fun setActive() { reports += "setActive" }
    override suspend fun setInactive() { reports += "setInactive" }
    override suspend fun disconnect(cause: SystemDisconnect) { reports += "disconnect $cause" }
}

private class FakeSystemCalls : SystemCalls {
    class Added(val info: SystemCallInfo, val requests: SystemCallRequests, val control: FakeControl)

    val registered = CopyOnWriteArrayList<Boolean>()
    val added = CopyOnWriteArrayList<Added>()

    override fun register(supportsVideo: Boolean) {
        registered += supportsVideo
    }

    override suspend fun addCall(
        info: SystemCallInfo,
        requests: SystemCallRequests,
        session: suspend CoroutineScope.(SystemCallControl) -> Unit,
    ) {
        val control = FakeControl()
        added += Added(info, requests, control)
        coroutineScope { launch { session(control) } }
    }
}

private fun snap(
    state: CallState,
    direction: Direction = Direction.Incoming,
    video: Boolean = false,
    held: Boolean = false,
    answered: Boolean = false,
    remote: String = "sip:2003@test",
) = CallSnapshot(1, direction, state, video, held, false, answered, remote, "")

private fun ended(kind: CallEndKind) = CallState.Ended(CallEnd(kind, null, "", ""))

/** A phone on a fake Core with a controller on a fake Telecom, all on the test's scheduler. */
@OptIn(ExperimentalCoroutinesApi::class)
private class Fixture(test: TestScope, onRoute: (AudioRoute) -> Unit = {}) {
    val core = FakeCore()
    val system = FakeSystemCalls()
    val errors = CopyOnWriteArrayList<String>()
    private val dispatcher = StandardTestDispatcher(test.testScheduler)
    val phone = Phone(MediaOptions.Custom, null, core, dispatcher)
    val controller = SystemCallController(
        phone, system, TelecomConfig("WiseSip"), CoroutineScope(dispatcher + Job()),
        onRoute = onRoute,
        log = { message, _ -> errors += message },
    )
    val test = test

    fun send(call: CallSnapshot) {
        core.send(call)
        test.runCurrent()
    }

    fun close() {
        controller.close()
        phone.close()
    }
}

private suspend fun refused(block: suspend () -> Unit): PhoneException {
    try {
        block()
    } catch (e: PhoneException) {
        return e
    }
    fail("the request was confirmed; it should have been refused")
    error("unreachable")
}

@OptIn(ExperimentalCoroutinesApi::class)
class SystemCallControllerTest {
    @Test
    fun anIncomingVideoCallIsAddedAndAnAnswerIsConfirmedOrRefusedByTheCore() = runTest {
        val f = Fixture(this)
        assertEquals("the app registers with Telecom with video", listOf(true), f.system.registered)

        f.send(snap(CallState.Incoming, video = true))

        assertEquals(listOf(SystemCallInfo("2003", "2003", incoming = true, video = true)), f.system.added.map { it.info })
        val requests = f.system.added.single().requests
        requests.answer(video = true)
        assertEquals(listOf("answer 1 true"), f.core.commands.toList())

        f.core.refuseWith = PhoneError.WrongState
        assertEquals(PhoneError.WrongState, refused { requests.answer(video = true) }.error)
        f.close()
    }

    @Test
    fun disconnectHoldAndUnholdRequestsReachTheCoreAndAreConfirmed() = runTest {
        class Row(
            val name: String,
            val before: CallSnapshot,
            val request: suspend (SystemCallRequests) -> Unit,
            val command: String,
            /** What the core reports once it has obeyed, when the request waits for it. */
            val after: CallSnapshot?,
        )
        val rows = listOf(
            Row("disconnect an active call", snap(CallState.Active, answered = true), { it.disconnect() }, "hangUp 1", null),
            Row("disconnect a ringing call", snap(CallState.Incoming), { it.disconnect() }, "decline 1", null),
            Row(
                "hold", snap(CallState.Active, answered = true), { it.setInactive() }, "hold 1",
                snap(CallState.Active, held = true, answered = true),
            ),
            Row(
                "unhold", snap(CallState.Active, held = true, answered = true), { it.setActive() }, "resume 1",
                snap(CallState.Active, answered = true),
            ),
        )
        for (row in rows) {
            val f = Fixture(this)
            f.send(row.before)
            val requests = f.system.added.single().requests

            val answer = async { row.request(requests) }
            runCurrent()
            assertEquals(row.name, listOf(row.command), f.core.commands.toList())
            row.after?.let {
                assertTrue("${row.name}: waits for the core's change", answer.isActive)
                f.send(it)
            }
            answer.await()
            f.close()
        }
    }

    @Test
    fun theRouteTelecomChoosesReachesTheAudioDriversOutput() = runTest {
        assertEquals(AudioOutput.Earpiece, AudioRoute.Earpiece.toOutput())
        assertEquals(AudioOutput.Speaker, AudioRoute.Speaker.toOutput())
        assertEquals(AudioOutput.Bluetooth, AudioRoute.Bluetooth.toOutput())
        assertEquals(AudioOutput.WiredHeadset, AudioRoute.WiredHeadset.toOutput())
        assertEquals(AudioOutput.Default, AudioRoute.Unknown.toOutput())

        val routes = CopyOnWriteArrayList<AudioRoute>()
        val f = Fixture(this, onRoute = { routes += it })
        f.send(snap(CallState.Incoming))
        f.system.added.single().control.routes.emit(AudioRoute.Speaker)
        runCurrent()
        assertEquals(listOf(AudioRoute.Speaker), routes.toList())
        f.close()
    }

    @Test
    fun theWayACallEndsDecidesTheDisconnectCauseTelecomHears() = runTest {
        val rows = listOf(
            Triple(CallEndKind.RemoteHangup, snap(CallState.Active, answered = true), SystemDisconnect.Remote),
            Triple(CallEndKind.Missed, snap(CallState.Incoming), SystemDisconnect.Missed),
            Triple(CallEndKind.Busy, snap(CallState.Active, Direction.Outgoing, answered = false), SystemDisconnect.Busy),
            Triple(CallEndKind.Network, snap(CallState.Active, answered = true), SystemDisconnect.Error),
            Triple(CallEndKind.LocalHangup, snap(CallState.Active, answered = true), SystemDisconnect.Local),
            Triple(CallEndKind.LocalDeclined, snap(CallState.Incoming), SystemDisconnect.Local),
            Triple(CallEndKind.Declined, snap(CallState.Active, Direction.Outgoing), SystemDisconnect.Error),
        )
        for ((kind, before, cause) in rows) {
            val f = Fixture(this)
            f.send(before)
            val control = f.system.added.single().control

            f.send(before.copy(state = ended(kind), answered = before.answered))

            assertEquals("$kind", listOf("disconnect $cause"), control.reports.filter { it.startsWith("disconnect") })
            f.close()
        }
    }
}
