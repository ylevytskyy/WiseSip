package org.wisesip

import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CyclicBarrier
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.concurrent.thread
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.first
import org.wisesip.internal.CoreEvent
import org.wisesip.internal.Native
import org.wisesip.internal.NativeCoreBridge
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.async
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
private fun TestScope.fakePhone(core: FakeCore, media: MediaOptions = MediaOptions.Custom): Phone =
    Phone(media, null, core, StandardTestDispatcher(testScheduler))

@OptIn(ExperimentalCoroutinesApi::class)
class SessionEdgesTest {
    @Test
    fun aCallCreatedOrEndedBeforeDialReturnsIsTheSameCallObject() = runTest {
        val core = FakeCore()
        val phone = Phone(MediaOptions.Custom, null, core, UnconfinedTestDispatcher(testScheduler))

        core.duringDial = { id -> core.send(snapshot(id, Direction.Outgoing, CallState.Calling, video = true, remote = "2003")) }
        val first = phone.startCall("2003")
        assertEquals(listOf(first), phone.calls.value)
        assertEquals(first, phone.activeCall.value)

        core.duringDial = { id ->
            core.send(snapshot(id, Direction.Outgoing, CallState.Calling, remote = "2003"))
            core.send(snapshot(id, Direction.Outgoing, CallState.Ended(end(CallEndKind.NotFound, 404)), remote = "2003"))
        }
        val second = phone.startCall("2004")

        assertEquals("the ended call is not added again", listOf(first), phone.calls.value)
        assertEquals(CallEndKind.NotFound, second.awaitEnded().kind)
        assertEquals(2L, second.id)
    }

    @Test
    fun onlySyntheticMediaSetsTheCoreInputsAtStart() = runTest {
        for (media in MediaOptions.entries) {
            val core = FakeCore()
            Phone(media, null, core, StandardTestDispatcher(testScheduler))

            val expected = if (media == MediaOptions.Synthetic) listOf("setInputs 1 1") else emptyList()
            assertEquals("$media", expected, core.commands.toList())
        }
    }

    @Test
    fun stopSuspendsUntilTheStoppedEventAndRegistrationFollowsTheCore() = runTest {
        val core = FakeCore()
        val phone = Phone(MediaOptions.Custom, null, core, StandardTestDispatcher(testScheduler))
        core.send(CoreEvent.RegistrationChanged(Registration.Registered(60)))
        runCurrent()
        assertEquals(Registration.Registered(60), phone.registration.value)

        core.send(CoreEvent.RegistrationChanged(Registration.Stopped))
        phone.stop()

        assertEquals(Registration.Stopped, phone.registration.value)
        assertEquals(listOf("stop"), core.commands.toList())
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
class SessionTest {
    @Test
    fun anIncomingCallFollowsTheSnapshotsFromCreatedToEnded() = runTest {
        val core = FakeCore()
        val phone = fakePhone(core)
        val announced = mutableListOf<Call>()
        backgroundScope.launch(StandardTestDispatcher(testScheduler)) { phone.incomingCalls.toList(announced) }
        runCurrent()

        core.send(snapshot(state = CallState.Incoming, video = true))
        runCurrent()
        val call = phone.calls.value.single()
        assertEquals(1L, call.id)
        assertEquals(call, phone.incomingCall.value)
        assertNull(phone.activeCall.value)
        assertEquals(CallState.Incoming, call.state.value)
        assertTrue("an offered video shows before the answer", call.hasVideo.value)
        assertEquals(listOf(call), announced)

        core.send(snapshot(state = CallState.Active, video = false, answered = true))
        runCurrent()
        assertEquals(listOf(call), phone.calls.value)
        assertNull(phone.incomingCall.value)
        assertEquals(call, phone.activeCall.value)
        assertEquals(CallState.Active, call.state.value)
        assertEquals("the answer's video, not the offer's", false, call.hasVideo.value)
        assertEquals(false, call.isRemoteOnHold.value)

        core.send(snapshot(state = CallState.Active, answered = true, remoteHeld = true))
        runCurrent()
        assertEquals(true, call.isRemoteOnHold.value)
        assertEquals(call, phone.activeCall.value)

        core.send(snapshot(state = CallState.Active, answered = true, remoteHeld = false))
        runCurrent()
        assertEquals(false, call.isRemoteOnHold.value)

        val over = end(CallEndKind.RemoteHangup)
        core.send(snapshot(state = CallState.Ended(over), answered = true))
        runCurrent()
        assertEquals(CallState.Ended(over), call.state.value)
        assertEquals(emptyList<Call>(), phone.calls.value)
        assertNull(phone.activeCall.value)
        assertNull(phone.incomingCall.value)
        assertEquals("the call was announced once", listOf(call), announced)
    }

    @Test
    fun anOutgoingCallThatIsDeclinedFailsAwaitConnectedAndAnAnsweredOneReturns() = runTest {
        val core = FakeCore()
        val phone = fakePhone(core)

        val declined = phone.startCall("2003")
        core.send(snapshot(1, Direction.Outgoing, CallState.Calling, video = true, remote = "2003"))
        val failure = async { runCatching { declined.awaitConnected() }.exceptionOrNull() }
        val first = async { declined.awaitEnded() }
        runCurrent()
        val refusal = end(CallEndKind.Declined, 603)
        core.send(snapshot(1, Direction.Outgoing, CallState.Ended(refusal), video = true, remote = "2003"))
        runCurrent()
        assertEquals(CallFailedException::class, failure.await()!!::class)
        assertEquals(refusal, (failure.await() as CallFailedException).end)
        assertEquals(refusal, first.await())
        assertEquals("awaitEnded after the end", refusal, declined.awaitEnded())

        val answered = phone.startCall("2003")
        core.send(snapshot(2, Direction.Outgoing, CallState.Calling, remote = "2003"))
        val connected = async { answered.awaitConnected() }
        runCurrent()
        assertTrue("still waiting while the call rings out", connected.isActive)
        core.send(snapshot(2, Direction.Outgoing, CallState.Active, answered = true, remote = "2003"))
        runCurrent()
        connected.await()
        val hangUp = end(CallEndKind.LocalHangup)
        core.send(snapshot(2, Direction.Outgoing, CallState.Ended(hangUp), answered = true, remote = "2003"))
        runCurrent()
        assertEquals("awaitEnded after the end", hangUp, answered.awaitEnded())
        answered.awaitConnected()
    }

    @Test
    fun aCommandTheCoreRefusesThrowsPhoneExceptionWithItsError() = runTest {
        val core = FakeCore()
        val phone = fakePhone(core)
        core.send(snapshot(state = CallState.Active, answered = true))
        runCurrent()
        val call = phone.calls.value.single()
        core.refuseWith = PhoneError.WrongState

        val thrown = assertThrows(PhoneException::class.java) { call.hold() }

        assertEquals(PhoneError.WrongState, thrown.error)
        assertEquals(listOf("hold 1"), core.commands.toList())
    }
}

class CancelledWaitTest {
    @Test
    fun aCancelledWaitForConnectedOrEndedEndsAtOnce() = runBlocking {
        val core = FakeCore()
        val phone = Phone(MediaOptions.Custom, null, core, Dispatchers.Default)
        val call = phone.startCall("2003")
        for (wait in listOf<suspend () -> Unit>({ call.awaitConnected() }, { call.awaitEnded() })) {
            val job = launch(Dispatchers.Default) { wait() }
            kotlinx.coroutines.delay(50)
            job.cancel()
            withTimeout(1000) { job.join() }
            assertTrue("the wait was cancelled", job.isCancelled)
        }
        phone.close()
    }
}

class RealPhonesTest {
    private fun account(user: TestServer.User) = Account(user.name, user.password, TestServer.host, TestServer.port)

    @Test
    fun twoRealPhonesCallEachOtherAndARefusedAccountThrows() {
        runBlocking(Dispatchers.Default) { withTimeout(REAL_TIME_MS) {
            val a = Phone.register(account(TestServer.a), MediaOptions.Synthetic)
            val b = Phone.register(account(TestServer.b), MediaOptions.Synthetic)
            try {
                val answering = launch(start = CoroutineStart.UNDISPATCHED) {
                    b.incomingCalls.first().answer(video = true)
                }

                val call = a.dial(TestServer.b.name, video = true)

                assertEquals(CallState.Active, call.state.value)
                answering.join()
                call.hangUp()
                assertEquals(CallEndKind.LocalHangup, call.awaitEnded().kind)
            } finally {
                a.stop()
                b.stop()
            }

            val refused = Account("9999", "wrong", TestServer.host, TestServer.port)
            // Synthetic media needs no Context, so the refusal comes from the registrar (Automatic without a Context throws InvalidArgument first).
            val thrown = assertThrows(RegistrationFailedException::class.java) { runBlocking { Phone.register(refused, MediaOptions.Synthetic) } }
            assertTrue("a registrar refusal status, got ${thrown.status}", thrown.status in listOf(401, 403, 407))
        } }
    }

    @Test
    fun aRefusedRegistrationCarriesTheSipStatusAndTheReason() {
        runBlocking(Dispatchers.Default) { withTimeout(REAL_TIME_MS) {
            val refused = Account("9999", "wrong", TestServer.host, TestServer.port)
            val thrown = assertThrows(RegistrationFailedException::class.java) { runBlocking { Phone.register(refused, MediaOptions.Synthetic) } }
            assertTrue("a registrar refusal status, got ${thrown.status}", thrown.status in listOf(401, 403, 407))
            assertTrue("the reason is not empty", thrown.reason.isNotBlank())
        } }
    }

    /** The domain does not resolve: only the outbound proxy can be where the phone's REGISTER goes. */
    @Test
    fun aPhoneRegistersThroughTheOutboundProxyForADomainThatDoesNotResolve() {
        runBlocking(Dispatchers.Default) { withTimeout(REAL_TIME_MS) {
            val account = Account(
                TestServer.a.name, TestServer.a.password, "pbx.invalid", TestServer.port,
                outboundProxy = "${TestServer.host}:${TestServer.port}",
            )
            val phone = Phone.register(account, MediaOptions.Synthetic)
            phone.stop()
        } }
    }

    @Test
    fun bothSidesOfACallHaveTheSipCallId() {
        runBlocking(Dispatchers.Default) { withTimeout(REAL_TIME_MS) {
            val a = Phone.register(account(TestServer.a), MediaOptions.Synthetic)
            val b = Phone.register(account(TestServer.b), MediaOptions.Synthetic)
            try {
                val incoming = async(start = CoroutineStart.UNDISPATCHED) {
                    b.incomingCalls.first().also { it.answer(video = false) }
                }

                val outgoing = a.dial(TestServer.b.name, video = false)
                val received = incoming.await()

                assertTrue("the caller's Call-ID", outgoing.sipCallId.isNotEmpty())
                assertTrue("the callee's Call-ID", received.sipCallId.isNotEmpty())
                if (TestServer.kind == "testproxy") assertEquals(outgoing.sipCallId, received.sipCallId)
                outgoing.hangUp()
                outgoing.awaitEnded()
            } finally {
                a.stop()
                b.stop()
            }
        } }
    }

    private companion object {
        const val REAL_TIME_MS = 60_000L
    }
}

/**
 * The JNI library checks a phone handle against its registry and then calls the Core without a
 * lock, so [NativeCoreBridge] has to keep every command away from a phone that is being stopped.
 * These tests run on the real library.
 */
class NativeCoreBridgeTest {
    private fun startRegistered(): NativeCoreBridge {
        val account = Account(TestServer.a.name, TestServer.a.password, TestServer.host, TestServer.port)
        val bridge = NativeCoreBridge.start(account, 48_000)
        try {
            runBlocking {
                withTimeout(WAIT_MS) {
                    bridge.events.first { it is CoreEvent.RegistrationChanged && it.registration is Registration.Registered }
                }
            }
        } catch (e: Throwable) {
            bridge.requestStop()
            throw e
        }
        return bridge
    }

    /** One of the commands a thread may issue, by number. */
    private fun issue(bridge: NativeCoreBridge, number: Int) {
        when (number % COMMAND_KINDS) {
            0 -> bridge.answer(7, true)
            1 -> bridge.hold(7)
            2 -> bridge.sendDtmf(7, "1")
            3 -> bridge.dial("2003", false)
            4 -> bridge.setMuted(number % 12 == 4)
            STATS -> runBlocking { assertNull(bridge.stats(7)) }
            else -> error("no command $number")
        }
    }

    @Test
    fun commandsRacingAStopOnlyAnswerNormallyOrStoppedAndNeverAfterIt() {
        val normal = setOf(PhoneError.NoSuchCall, PhoneError.NotRegistered, PhoneError.Busy, PhoneError.WrongState)
        repeat(ROUNDS) { round ->
            val bridge = startRegistered()
            val stopReturned = AtomicBoolean(false)
            val problems = CopyOnWriteArrayList<String>()
            val ready = CyclicBarrier(COMMAND_THREADS + 1)
            val threads = List(COMMAND_THREADS) { index ->
                thread(name = "commands-$index") {
                    ready.await()
                    var number = index
                    var after = 0
                    while (true) {
                        val afterStop = stopReturned.get()
                        try {
                            val command = number++
                            issue(bridge, command)
                            // stats answers null, not an exception, when the Core refuses
                            if (afterStop && command % COMMAND_KINDS != STATS) problems += "round $round: a command succeeded after the stop returned"
                        } catch (e: PhoneException) {
                            val allowed = if (afterStop) setOf(PhoneError.Stopped) else normal + PhoneError.Stopped
                            if (e.error !in allowed) problems += "round $round: ${e.error} (after stop: $afterStop)"
                        } catch (e: Throwable) {
                            problems += "round $round: $e"
                        }
                        if (afterStop && ++after >= COMMANDS_AFTER_STOP) break
                    }
                }
            }
            ready.await()
            Thread.sleep((round % 5).toLong())
            runBlocking { bridge.stop() }
            val seenOnReturn = bridge.stoppedEventSeen.get()
            stopReturned.set(true)
            threads.forEach { it.join(WAIT_MS) }

            assertTrue("round $round: stop returned before the stopped event", seenOnReturn)
            assertTrue("round $round: a command thread is stuck", threads.none { it.isAlive })
            assertEquals(emptyList<String>(), problems.toList())
            val events = runBlocking { withTimeout(WAIT_MS) { bridge.events.toList() } }
            assertEquals("round $round: the last event", CoreEvent.Stopped, events.last())
        }
    }

    @Test
    fun severalStopsAtOnceAllWaitForTheStoppedEventAndTheCoreStopsOnce() {
        repeat(ROUNDS) { round ->
            val bridge = startRegistered()
            val ready = CyclicBarrier(STOPPERS + 1)
            val early = CopyOnWriteArrayList<String>()
            val threads = List(STOPPERS) { index ->
                thread(name = "stop-$index") {
                    ready.await()
                    if (index % 3 == 2) bridge.requestStop()
                    runBlocking { bridge.stop() }
                    if (!bridge.stoppedEventSeen.get()) early += "round $round: stop $index returned early"
                }
            }
            ready.await()
            threads.forEach { it.join(WAIT_MS) }

            assertTrue("round $round: a stop is stuck", threads.none { it.isAlive })
            assertEquals(emptyList<String>(), early.toList())
        }
    }

    @Test
    fun aStopReturnsWhileNobodyReadsTheEvents() {
        val account = Account(TestServer.a.name, TestServer.a.password, TestServer.host, TestServer.port)
        val bridge = NativeCoreBridge.start(account, 48_000)

        runBlocking { withTimeout(WAIT_MS) { bridge.stop() } }

        assertTrue(bridge.stoppedEventSeen.get())
    }

    private fun testAccount() = Account(TestServer.a.name, TestServer.a.password, TestServer.host, TestServer.port)

    @Test
    fun aCoreWithAnotherAbiVersionThanTwoIsRefusedBeforeAPhoneStarts() {
        for (version in listOf(1, 3)) {
            val thrown = assertThrows(PhoneException::class.java) {
                NativeCoreBridge.start(testAccount(), 48_000, abiVersion = { version })
            }
            assertEquals("version $version", PhoneError.AbiMismatch, thrown.error)
        }
        NativeCoreBridge.start(testAccount(), 48_000, abiVersion = { 2 }).let { runBlocking { it.stop() } }
    }

    /** The Core's stopped event is lost: `Native.phoneStop` returns and the listener never saw it. */
    @Test
    fun aStopWhoseStoppedEventIsLostStillReturnsAndFinishesTheEvents() {
        val handles = CopyOnWriteArrayList<Long>()
        val bridge = NativeCoreBridge.start(testAccount(), 48_000, nativeStop = { handle -> handles += handle; 0 })
        val phone = Phone(MediaOptions.Custom, null, bridge, Dispatchers.Default)
        try {
            runBlocking { withTimeout(WAIT_MS) { phone.stop() } }

            assertEquals("the real stop ran only through the seam", 1, handles.size)
        } finally {
            // The seam did not stop the phone; the real stop frees it.
            handles.forEach { Native.phoneStop(it) }
        }
    }

    /** The picture starts at the buffer's position and must fit between it and the limit. */
    @Test
    fun pushVideoReadsFromThePositionAndRefusesWhatDoesNotFitAfterIt() {
        val bridge = NativeCoreBridge.start(Account(TestServer.a.name, TestServer.a.password, TestServer.host, TestServer.port), 48_000)
        try {
            val picture = 4 * 64 * 64
            val buffer = java.nio.ByteBuffer.allocateDirect(picture + 100)
            buffer.position(100)
            bridge.pushVideo(5, 64, 64, 0, buffer, 4 * 64, null, 0, null, 0)
            assertEquals("the buffer is not moved", 100, buffer.position())

            buffer.position(101)
            val thrown = assertThrows(PhoneException::class.java) {
                bridge.pushVideo(5, 64, 64, 0, buffer, 4 * 64, null, 0, null, 0)
            }
            assertEquals(PhoneError.InvalidArgument, thrown.error)

            buffer.position(0).limit(picture - 1)
            assertEquals(
                PhoneError.InvalidArgument,
                assertThrows(PhoneException::class.java) {
                    bridge.pushVideo(5, 64, 64, 0, buffer, 4 * 64, null, 0, null, 0)
                }.error,
            )
        } finally {
            runBlocking { bridge.stop() }
        }
    }

    /** The same race as in `NativeTest`, through the public [Phone]: two threads start and stop phones in a loop. */
    @Test
    fun twoThreadsStartingAndStoppingPhonesThroughPhoneNeverCrash() {
        val failures = CopyOnWriteArrayList<String>()
        val ready = CyclicBarrier(2)
        val threads = listOf(TestServer.a, TestServer.b).mapIndexed { index, user ->
            thread(name = "phone-loop-$index") {
                ready.await()
                repeat(PHONE_LOOPS) { round ->
                    try {
                        val phone = Phone(Account(user.name, user.password, TestServer.host, TestServer.port), MediaOptions.Custom)
                        runBlocking { withTimeout(WAIT_MS) { phone.stop() } }
                        if (phone.registration.value != Registration.Stopped) {
                            failures += "thread $index round $round: registration ${phone.registration.value}"
                        }
                    } catch (e: Throwable) {
                        failures += "thread $index round $round: $e"
                    }
                }
            }
        }
        threads.forEach { it.join(120_000) }

        assertTrue("a phone thread is stuck", threads.none { it.isAlive })
        assertEquals(emptyList<String>(), failures.toList())
    }

    private companion object {
        const val ROUNDS = 40
        const val PHONE_LOOPS = 15
        const val COMMAND_THREADS = 4
        const val COMMAND_KINDS = 6
        const val STATS = 5
        const val STOPPERS = 4
        const val COMMANDS_AFTER_STOP = 12
        const val WAIT_MS = 20_000L
    }
}
