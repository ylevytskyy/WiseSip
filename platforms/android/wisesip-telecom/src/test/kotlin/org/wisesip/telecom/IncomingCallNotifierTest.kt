package org.wisesip.telecom

import java.nio.ByteBuffer
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Test
import org.wisesip.CallEnd
import org.wisesip.CallEndKind
import org.wisesip.CallState
import org.wisesip.CallStats
import org.wisesip.Direction
import org.wisesip.MediaOptions
import org.wisesip.Phone
import org.wisesip.internal.CallSnapshot
import org.wisesip.internal.CoreBridge
import org.wisesip.internal.CoreEvent

/** A [CoreBridge] a test drives by hand; every command is recorded. */
private class RecordingCore : CoreBridge {
    private val channel = Channel<CoreEvent>(Channel.UNLIMITED)
    override val events: Flow<CoreEvent> = channel.receiveAsFlow()
    override var onAudio: ((call: Long, samples: ShortArray, sampleRate: Int) -> Unit)? = null
    val commands = CopyOnWriteArrayList<String>()

    fun send(call: CallSnapshot) {
        channel.trySend(CoreEvent.CallChanged(call))
    }

    override fun dial(target: String, video: Boolean): Long = 1L.also { commands += "dial $target $video" }
    override fun answer(call: Long, video: Boolean) { commands += "answer $call $video" }
    override fun decline(call: Long) { commands += "decline $call" }
    override fun hangUp(call: Long) { commands += "hangUp $call" }
    override fun hold(call: Long) { commands += "hold $call" }
    override fun resume(call: Long) { commands += "resume $call" }
    override fun sendDtmf(call: Long, digits: String) { commands += "dtmf $call $digits" }
    override fun setMuted(muted: Boolean) = Unit
    override fun setCameraEnabled(enabled: Boolean) = Unit
    override fun setInputs(audio: Int, video: Int) = Unit
    override suspend fun stats(call: Long): CallStats? = null
    override fun pushAudio(samples: ShortArray, frames: Int, sampleRate: Int, channels: Int) = Unit
    override fun pushVideo(
        format: Int, width: Int, height: Int, rotation: Int,
        plane0: ByteBuffer, stride0: Int, plane1: ByteBuffer?, stride1: Int, plane2: ByteBuffer?, stride2: Int,
    ) = Unit

    override fun requestStop() = Unit
    override suspend fun stop() = Unit
}

private class FakeNotifier : Notifier {
    val posted = CopyOnWriteArrayList<CallNotification>()
    val cancelled = CopyOnWriteArrayList<Long>()
    override fun post(notification: CallNotification) { posted += notification }
    override fun cancel(callId: Long) { cancelled += callId }
}

private class FakeRinger : Ringer {
    /** "sound vibrate" for each start; "stop" for each stop. */
    val log = CopyOnWriteArrayList<String>()
    override fun start(sound: Boolean, vibrate: Boolean) { log += "start sound=$sound vibrate=$vibrate" }
    override fun stop() { log += "stop" }
}

private fun snap(state: CallState, video: Boolean = false, answered: Boolean = false) =
    CallSnapshot(1, Direction.Incoming, state, video, false, false, answered, "sip:2003@test", "")

@OptIn(ExperimentalCoroutinesApi::class)
private class UiFixture(private val test: TestScope, mode: RingerMode = RingerMode.Normal) {
    val core = RecordingCore()
    val notifier = FakeNotifier()
    val ringer = FakeRinger()
    private val dispatcher = StandardTestDispatcher(test.testScheduler)
    val phone = Phone(MediaOptions.Custom, null, core, dispatcher)
    val ui = IncomingCallNotifier(phone, notifier, ringer, { mode }, vibrate = true, scope = CoroutineScope(dispatcher + Job()))

    fun send(call: CallSnapshot) {
        core.send(call)
        test.runCurrent()
    }

    fun close() {
        ui.close()
        phone.close()
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
class IncomingCallNotifierTest {
    @Test
    fun anIncomingVideoCallIsNotifiedAndRungAnswerGoesToTheCoreAndTheNotificationBecomesTheOngoingOne() = runTest {
        val f = UiFixture(this)
        f.send(snap(CallState.Incoming, video = true))

        assertEquals(
            "one incoming notification: the caller, both actions, a full-screen intent",
            listOf(CallNotification(1, "2003", CallNotification.Kind.Incoming, video = true, listOf(CallAction.Answer, CallAction.Decline), fullScreenIntent = true)),
            f.notifier.posted.toList(),
        )
        assertEquals(listOf("start sound=true vibrate=true"), f.ringer.log.toList())

        f.ui.onAction(1, CallAction.Answer)
        assertEquals("the answer carries the call's video", listOf("answer 1 true"), f.core.commands.toList())
        f.send(snap(CallState.Active, video = true, answered = true))

        assertEquals("the ringer stopped", listOf("start sound=true vibrate=true", "stop"), f.ringer.log.toList())
        assertEquals(
            CallNotification(1, "2003", CallNotification.Kind.Ongoing, video = true, listOf(CallAction.HangUp), fullScreenIntent = false),
            f.notifier.posted.last(),
        )
        assertEquals("nothing was removed yet", emptyList<Long>(), f.notifier.cancelled.toList())
        f.close()
    }

    @Test
    fun aCallThatEndsAsMissedRemovesTheNotificationAndStopsTheRinger() = runTest {
        val f = UiFixture(this)
        f.send(snap(CallState.Incoming))
        f.send(snap(CallState.Ended(CallEnd(CallEndKind.Missed, null, "", ""))))

        assertEquals(listOf(1L), f.notifier.cancelled.toList())
        assertEquals(listOf("start sound=true vibrate=true", "stop"), f.ringer.log.toList())
        f.close()
    }

    @Test
    fun whatKeepsTheScreenFromShowingIsNamedForEachSwitch() {
        assertEquals(emptyList<IncomingCallUiProblem>(), incomingCallUiProblemsOf(notificationsAllowed = true, fullScreenIntentAllowed = true))
        assertEquals(
            listOf(IncomingCallUiProblem.NotificationsNotAllowed),
            incomingCallUiProblemsOf(notificationsAllowed = false, fullScreenIntentAllowed = true),
        )
        assertEquals(
            listOf(IncomingCallUiProblem.FullScreenIntentNotAllowed),
            incomingCallUiProblemsOf(notificationsAllowed = true, fullScreenIntentAllowed = false),
        )
        assertEquals(
            listOf(IncomingCallUiProblem.NotificationsNotAllowed, IncomingCallUiProblem.FullScreenIntentNotAllowed),
            incomingCallUiProblemsOf(notificationsAllowed = false, fullScreenIntentAllowed = false),
        )
    }

    @Test
    fun theRingerModeDecidesWhatTheRingerIsAskedFor() = runTest {
        val rows = listOf(
            RingerMode.Silent to emptyList<String>(),
            RingerMode.Vibrate to listOf("start sound=false vibrate=true"),
            RingerMode.Normal to listOf("start sound=true vibrate=true"),
        )
        for ((mode, expected) in rows) {
            val f = UiFixture(this, mode)
            f.send(snap(CallState.Incoming))
            assertEquals("ringer mode $mode", expected, f.ringer.log.toList())
            f.close()
        }
    }
}
