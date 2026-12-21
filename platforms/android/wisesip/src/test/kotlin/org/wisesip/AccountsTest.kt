package org.wisesip

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.first
import java.util.concurrent.CountDownLatch
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertSame
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.wisesip.conformance.CallEvent
import org.wisesip.conformance.callEndBreach
import org.wisesip.conformance.callEventOf
import org.wisesip.internal.BridgeCore
import org.wisesip.internal.CoreBridge
import org.wisesip.internal.CoreEvent
import org.wisesip.internal.Native
import org.wisesip.internal.NativeBridgeCore
import org.wisesip.internal.NativeCoreBridge
import org.wisesip.media.AudioDriver
import org.wisesip.media.BridgeMedia
import org.wisesip.media.CameraDriver
import org.wisesip.media.PictureSink

@OptIn(ExperimentalCoroutinesApi::class)
class AccountsTest {
    private val a = Account("2001", "pw", "test")
    private val b = Account("2003", "pw", "test")

    private class Rig(
        val accounts: Accounts,
        val bridge: FakeBridgeCore,
        val cores: Map<Account, FakeCore>,
        val started: AtomicInteger,
    )

    /** A core whose stop does its work and then fails, as a Core that cannot free its phone would. */
    private class FailingStopCore(private val inner: FakeCore) : CoreBridge by inner {
        override suspend fun stop() {
            inner.stop()
            throw PhoneException(PhoneError.WrongState)
        }
    }

    /** A core whose stop waits for [gate], does its work, and then fails when [fail] is set. */
    private class GatedStopCore(
        private val inner: FakeCore,
        val gate: kotlinx.coroutines.CompletableDeferred<Unit>,
        private val fail: Boolean,
    ) : CoreBridge by inner {
        override suspend fun stop() {
            gate.await()
            inner.stop()
            if (fail) throw PhoneException(PhoneError.Busy)
        }
    }

    private fun kotlinx.coroutines.test.TestScope.rig(vararg users: Account, failingStop: Set<Account> = emptySet(), gatedUser: Account? = null, gate: kotlinx.coroutines.CompletableDeferred<Unit>? = null, gatedFail: Boolean = false, phoneDispatcher: kotlinx.coroutines.CoroutineDispatcher? = null): Rig {
        val bridge = FakeBridgeCore()
        val cores = users.mapIndexed { i, user -> user to FakeCore().also { it.phoneKey = 100L + i } }.toMap()
        bridge.phoneCores = cores.values.toList()
        val started = AtomicInteger()
        val accounts = Accounts(
            MediaOptions.Custom, null, bridge,
            { account, _ ->
                started.incrementAndGet()
                cores.getValue(account).let {
                    when {
                        account == gatedUser -> GatedStopCore(it, gate!!, gatedFail)
                        account in failingStop -> FailingStopCore(it)
                        else -> it
                    }
                }
            },
            phoneDispatcher ?: UnconfinedTestDispatcher(testScheduler),
        )
        return Rig(accounts, bridge, cores, started)
    }

    private fun kotlinx.coroutines.test.TestScope.collect(accounts: Accounts): MutableList<AccountEvent> {
        val seen = mutableListOf<AccountEvent>()
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { accounts.events.collect { seen += it } }
        return seen
    }

    @Test
    fun eventsOfTwoPhonesWithTheSameCallIdCarryTheirOwnAccount() = runTest {
        val rig = rig(a, b)
        val seen = collect(rig.accounts)
        rig.accounts.add(a)
        rig.accounts.add(b)

        rig.cores.getValue(a).send(CoreEvent.RegistrationChanged(Registration.Registered(60)))
        rig.cores.getValue(a).send(snapshot(id = 1, remote = "sip:2003@test"))
        rig.cores.getValue(b).send(snapshot(id = 1, remote = "sip:2001@test"))
        rig.cores.getValue(b).send(snapshot(id = 1, state = CallState.Active, answered = true))

        val registrations = seen.filterIsInstance<AccountEvent.RegistrationChanged>()
        assertEquals(listOf(a), registrations.map { it.account })
        val incoming = seen.filterIsInstance<AccountEvent.Incoming>()
        assertEquals(listOf(a, b), incoming.map { it.account })
        assertNotSame(incoming[0].call, incoming[1].call)
        assertEquals(listOf(a, b), incoming.map { it.call.account })
        val changed = seen.filterIsInstance<AccountEvent.CallChanged>()
        assertEquals(listOf(b), changed.map { it.account })
        assertSame(incoming[1].call, changed[0].call)
        assertEquals(listOf(a, b), rig.accounts.list.value)
        assertEquals(2, rig.accounts.phones.value.size)
    }

    @Test
    fun modesFromTheBridgeUpdateTheCallAndMergeNamesBothLegs() = runTest {
        val rig = rig(a, b)
        val seen = collect(rig.accounts)
        rig.accounts.add(a)
        rig.accounts.add(b)
        rig.cores.getValue(a).send(snapshot(id = 1, state = CallState.Active, answered = true))
        rig.cores.getValue(b).send(snapshot(id = 1, state = CallState.Active, answered = true))
        val callA = rig.accounts.phones.value[0].calls.value.single()
        val callB = rig.accounts.phones.value[1].calls.value.single()
        assertEquals(Accounts.Mode.Idle, callA.mode.value)

        rig.bridge.emitMode(100L, 2)
        rig.bridge.emitMode(101L, 1)
        assertEquals(Accounts.Mode.Private, callA.mode.value)
        assertEquals(Accounts.Mode.Held, callB.mode.value)
        val modes = seen.filterIsInstance<AccountEvent.ModeChanged>()
        assertEquals(listOf(a to Accounts.Mode.Private, b to Accounts.Mode.Held), modes.map { it.account to it.mode })
        assertSame(callA, modes[0].call)

        rig.accounts.merge(listOf(callA, callB))
        rig.accounts.split(callA)
        rig.accounts.focus(callB)
        rig.accounts.hold(callB)
        assertEquals(listOf("merge 100,101", "split 100", "focus 101", "hold 101"), rig.bridge.commands.toList())

        for (error in listOf(PhoneError.Merged, PhoneError.NotMerged, PhoneError.WrongState)) {
            rig.bridge.refuseWith = error
            assertEquals(error, assertThrows(PhoneException::class.java) { rig.accounts.merge(listOf(callA, callB)) }.error)
            assertEquals(error, assertThrows(PhoneException::class.java) { rig.accounts.split(callA) }.error)
        }
    }

    @Test
    fun aModeThatArrivesBeforeTheCallIsKnownIsNotLost() = runTest {
        val rig = rig(a)
        rig.bridge.emitMode(100L, 3)
        rig.accounts.add(a)
        rig.cores.getValue(a).send(snapshot(id = 1, state = CallState.Active, answered = true))
        assertEquals(Accounts.Mode.Merged, rig.accounts.phones.value[0].calls.value.single().mode.value)
    }

    @Test
    fun audioGoesThroughTheBridge() = runTest {
        val rig = rig(a)
        val heard = mutableListOf<Int>()
        rig.accounts.onAudio = { samples, rate -> heard += samples.size + rate }
        rig.bridge.onAudio?.invoke(ShortArray(960), 48_000)
        assertEquals(listOf(960 + 48_000), heard)
        rig.accounts.pushAudio(ShortArray(960), 48_000, 1)
        assertEquals(listOf("pushAudio 960 48000 1"), rig.bridge.commands.toList())
    }

    @Test
    fun anUnknownAccountOrADuplicateIsInvalidAndRemoveStopsOnlyThatPhone() = runTest {
        val rig = rig(a, b)
        rig.accounts.add(a)
        rig.accounts.add(b)
        assertEquals(PhoneError.InvalidArgument, assertThrows(PhoneException::class.java) { rig.accounts.add(a) }.error)
        val stranger = Account("2099", "pw", "test")
        assertEquals(
            PhoneError.InvalidArgument,
            assertThrows(PhoneException::class.java) { rig.accounts.startCall(stranger, "2001") }.error,
        )

        val call = rig.accounts.startCall(a, "2003", video = false)
        assertEquals(a, call.account)
        assertEquals(listOf("dial 2003 false"), rig.cores.getValue(a).commands.toList())

        rig.accounts.remove(a)
        assertEquals(listOf(b), rig.accounts.list.value)
        assertTrue("stop" in rig.cores.getValue(a).commands)
        assertTrue("stop" !in rig.cores.getValue(b).commands)
        assertEquals(PhoneError.NoSuchCall, assertThrows(PhoneException::class.java) { rig.accounts.merge(listOf(call)) }.error)
    }

    @Test
    fun stopWaitsForARemovalInFlightAndStopsItsPhoneBeforeTheBridge() = runTest {
        val gate = kotlinx.coroutines.CompletableDeferred<Unit>()
        val rig = rig(a, b, gatedUser = a, gate = gate)
        rig.accounts.add(a)
        rig.accounts.add(b)
        val removing = launch { rig.accounts.remove(a) }
        testScheduler.runCurrent()
        val stopping = launch { rig.accounts.stop() }
        testScheduler.runCurrent()
        assertTrue("stop returned while a removal was in flight", stopping.isActive)
        assertTrue("the Bridge was stopped under a running phone", "stop" !in rig.bridge.commands)

        gate.complete(Unit)
        testScheduler.advanceUntilIdle()
        assertTrue(removing.isCompleted && stopping.isCompleted)
        assertEquals(2, rig.bridge.stoppedPhonesWhenStopped)
        assertEquals("stop", rig.bridge.commands.last())
    }

    @Test
    fun aRemovalThatFailsIsTheFailureStopReportsAndTheBridgeStillStops() = runTest {
        val gate = kotlinx.coroutines.CompletableDeferred<Unit>()
        val rig = rig(a, b, gatedUser = a, gate = gate, gatedFail = true)
        rig.accounts.add(a)
        rig.accounts.add(b)
        val removalFailure = kotlinx.coroutines.CompletableDeferred<Throwable?>()
        launch { removalFailure.complete(runCatching { rig.accounts.remove(a) }.exceptionOrNull()) }
        testScheduler.runCurrent()
        val stopFailure = kotlinx.coroutines.CompletableDeferred<Throwable?>()
        launch { stopFailure.complete(runCatching { rig.accounts.stop() }.exceptionOrNull()) }
        testScheduler.runCurrent()

        gate.complete(Unit)
        testScheduler.advanceUntilIdle()
        assertEquals(PhoneError.Busy, (stopFailure.getCompleted() as PhoneException).error)
        assertEquals(PhoneError.Busy, (removalFailure.getCompleted() as PhoneException).error)
        assertEquals("stop", rig.bridge.commands.last())
        assertTrue("stop" in rig.cores.getValue(b).commands)
    }

    @Test
    fun stopStopsThePhonesBeforeTheBridge() = runTest {
        val rig = rig(a, b)
        rig.accounts.add(a)
        rig.accounts.add(b)
        rig.accounts.stop()
        assertEquals(2, rig.bridge.stoppedPhonesWhenStopped)
        assertEquals("stop", rig.bridge.commands.last())
    }

    @Test
    fun everyCommandAfterAStopHasBegunThrowsStoppedAndAddStartsNoPhone() = runTest {
        val rig = rig(a, b)
        val phone = rig.accounts.add(a)
        rig.cores.getValue(a).send(snapshot(id = 1, state = CallState.Active, answered = true))
        val call = phone.calls.value.single()
        rig.accounts.stop()
        val startedBefore = rig.started.get()

        val commands = listOf<() -> Unit>(
            { rig.accounts.add(b) },
            { rig.accounts.startCall(a, "2003") },
            { rig.accounts.merge(listOf(call, call)) },
            { rig.accounts.split(call) },
            { rig.accounts.focus(call) },
            { rig.accounts.hold(call) },
            { rig.accounts.pushAudio(ShortArray(960), 48_000, 1) },
        )
        for (command in commands) {
            assertEquals(PhoneError.Stopped, assertThrows(PhoneException::class.java) { command() }.error)
        }
        assertEquals(startedBefore, rig.started.get())
        assertEquals(listOf("stop"), rig.bridge.commands.toList())
        rig.accounts.stop()
        assertEquals(listOf("stop"), rig.bridge.commands.toList())
    }

    @Test
    fun aSecondStopWaitsForTheFirstAndGivesItsResult() = runTest {
        val rig = rig(a, failingStop = setOf(a))
        rig.accounts.add(a)
        val first = assertThrows(PhoneException::class.java) { runBlocking { rig.accounts.stop() } }
        val second = assertThrows(PhoneException::class.java) { runBlocking { rig.accounts.stop() } }
        assertEquals(first.error, second.error)
    }

    @Test
    fun aPhoneThatFailsToStopDoesNotKeepTheOthersAndTheBridgeRunning() = runTest {
        val rig = rig(a, b, failingStop = setOf(a))
        rig.accounts.add(a)
        rig.accounts.add(b)
        val error = assertThrows(PhoneException::class.java) { runBlocking { rig.accounts.stop() } }
        assertEquals(PhoneError.WrongState, error.error)
        assertTrue("stop" in rig.cores.getValue(a).commands)
        assertTrue("stop" in rig.cores.getValue(b).commands)
        assertEquals("stop", rig.bridge.commands.last())
    }

    @Test
    fun aBridgeThatRefusesToStopIsReportedAndItsCallbacksStayAlive() = runTest {
        val rig = rig(a)
        rig.accounts.add(a)
        rig.bridge.refuseWith = PhoneError.WrongState
        val error = assertThrows(PhoneException::class.java) { runBlocking { rig.accounts.stop() } }
        assertEquals(PhoneError.WrongState, error.error)
        assertTrue("stop" in rig.cores.getValue(a).commands)
        assertTrue(rig.bridge.onAudio != null && rig.bridge.onMode != null)
    }

    @Test
    fun aModeAppliesToTheNewestActiveCallOfItsPhoneOnlyAndEndsWithThatCall() = runTest {
        val rig = rig(a)
        rig.accounts.add(a)
        rig.cores.getValue(a).send(snapshot(id = 1, state = CallState.Active, answered = true))
        rig.cores.getValue(a).send(snapshot(id = 2, state = CallState.Active, answered = true))
        val (first, second) = rig.accounts.phones.value[0].calls.value

        rig.bridge.emitMode(100L, 2)
        assertEquals(Accounts.Mode.Private, second.mode.value)
        assertEquals(Accounts.Mode.Idle, first.mode.value)

        // The call the mode belongs to ends: the mode goes with it and the other call is idle.
        rig.cores.getValue(a).send(snapshot(id = 2, state = CallState.Ended(end(CallEndKind.RemoteHangup)), answered = true))
        assertEquals(Accounts.Mode.Idle, first.mode.value)
        assertEquals(Accounts.Mode.Idle, second.mode.value)
    }

    /** The events of [call] in order, as short names. */
    private fun order(events: List<AccountEvent>, call: Call): List<String> = synchronized(events) { events.toList() }.mapNotNull {
        when {
            it is AccountEvent.ModeChanged && it.call === call -> "mode:" + it.mode.name
            // By what the call showed when the event was decided: by its state now, an earlier event would look like the end.
            it is AccountEvent.CallChanged && it.call === call -> if (it.endedWhenDecided) "ended" else "call"
            else -> null
        }
    }

    /** Waits up to 5 s for [condition]. */
    private fun awaitTrue(what: String, condition: () -> Boolean) {
        val until = System.nanoTime() + 5_000_000_000L
        while (!condition()) {
            if (System.nanoTime() > until) throw AssertionError("timed out waiting for $what")
            Thread.sleep(2)
        }
    }

    /** Collects every event on whichever thread sends it (no test dispatcher), into a thread-safe list. */
    private fun listen(accounts: Accounts, scope: kotlinx.coroutines.CoroutineScope): MutableList<AccountEvent> {
        val seen = java.util.concurrent.CopyOnWriteArrayList<AccountEvent>()
        scope.launch { accounts.events.collect { seen += it } }
        return seen
    }

    @Test
    fun whenTheEndComesBeforeTheIdleModeTheModeIsIdleWhenEndedFirstBecomesVisible() = runTest {
        // The phone runs on a real thread and the observer is Unconfined, so it sees Ended at the moment it is set.
        val rig = rig(a, phoneDispatcher = Dispatchers.Default)
        val scope = kotlinx.coroutines.CoroutineScope(Dispatchers.Unconfined)
        rig.accounts.add(a)
        rig.cores.getValue(a).send(snapshot(id = 1, state = CallState.Active, answered = true))
        awaitTrue("the call") { rig.accounts.phones.value[0].calls.value.isNotEmpty() }
        val call = rig.accounts.phones.value[0].calls.value.single()
        val before = listen(rig.accounts, scope)
        rig.bridge.emitMode(100L, 3)
        awaitTrue("the mode event") { "mode:Merged" in order(before, call) }
        assertEquals(Accounts.Mode.Merged, call.mode.value)
        val events = listen(rig.accounts, scope)
        val modeAtEnd = java.util.concurrent.atomic.AtomicReference<Accounts.Mode?>(null)
        val seenEnded = CountDownLatch(1)
        scope.launch {
            call.state.collect {
                if (it is CallState.Ended) {
                    modeAtEnd.compareAndSet(null, call.mode.value)
                    seenEnded.countDown()
                }
            }
        }

        rig.cores.getValue(a).send(snapshot(id = 1, state = CallState.Ended(end(CallEndKind.RemoteHangup)), answered = true))
        assertTrue(seenEnded.await(5, java.util.concurrent.TimeUnit.SECONDS))
        rig.bridge.emitMode(100L, 0) // the Core's idle, after the end
        rig.bridge.emitMode(100L, 3) // a stale mode after the end
        // Behind both modes: once it has come, they have been handled.
        rig.cores.getValue(a).send(CoreEvent.RegistrationChanged(Registration.Registered(1)))
        awaitTrue("the event after the modes") { events.any { it is AccountEvent.RegistrationChanged } }

        assertEquals(Accounts.Mode.Idle, modeAtEnd.get())
        assertEquals(Accounts.Mode.Idle, call.mode.value)
        // The app that reads events only learns the leg went idle before it learns the call ended; nothing follows.
        assertEquals(listOf("mode:Idle", "ended"), order(events, call))
        scope.cancel()
    }

    @Test
    fun whenTheIdleModeComesBeforeTheEndTheEndedEventIsTheCallsLastEvent() = runTest {
        val rig = rig(a)
        rig.accounts.add(a)
        rig.cores.getValue(a).send(snapshot(id = 1, state = CallState.Active, answered = true))
        val call = rig.accounts.phones.value[0].calls.value.single()
        rig.bridge.emitMode(100L, 3)
        val events = collect(rig.accounts)

        rig.bridge.emitMode(100L, 0)
        rig.cores.getValue(a).send(snapshot(id = 1, state = CallState.Ended(end(CallEndKind.RemoteHangup)), answered = true))

        assertEquals(listOf("mode:Idle", "ended"), order(events, call))
    }

    @Test
    fun aModeEventInFlightWhenTheCallEndsIsSentBeforeTheEndedEvent() = runTest {
        val rig = rig(a)
        rig.accounts.add(a)
        rig.cores.getValue(a).send(snapshot(id = 1, state = CallState.Active, answered = true))
        val call = rig.accounts.phones.value[0].calls.value.single()
        val events = collect(rig.accounts)
        val entered = CountDownLatch(1)
        val release = CountDownLatch(1)
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) {
            call.mode.collect {
                if (it == Accounts.Mode.Merged) {
                    entered.countDown()
                    release.await(5, java.util.concurrent.TimeUnit.SECONDS)
                }
            }
        }
        val mode = Thread { rig.bridge.emitMode(100L, 3) }.also { it.start() }
        assertTrue(entered.await(5, java.util.concurrent.TimeUnit.SECONDS))
        val end = Thread {
            rig.cores.getValue(a).send(snapshot(id = 1, state = CallState.Ended(end(CallEndKind.RemoteHangup)), answered = true))
        }.also { it.start() }
        // The end reaches the call while the mode is held open: the ended state must not be seen with a mode.
        var endedWithMode = false
        val until = System.nanoTime() + 300_000_000L
        while (System.nanoTime() < until) {
            if (call.state.value is CallState.Ended && call.mode.value != Accounts.Mode.Idle) endedWithMode = true
        }
        release.countDown()
        mode.join(5000)
        end.join(5000)

        assertTrue("the call showed Ended while its mode was not idle", !endedWithMode)
        assertEquals(Accounts.Mode.Idle, call.mode.value)
        assertEquals(listOf("mode:Merged", "mode:Idle", "ended"), order(events, call))
    }

    @Test
    fun anUnconfinedEventsCollectorAndAnUnconfinedCallsCollectorCannotDeadlockThePhoneAndAccountsLocks() = runTest {
        repeat(20) {
            val rig = rig(a, phoneDispatcher = Dispatchers.Default)
            val accounts = rig.accounts
            val phone = accounts.add(a)
            val core = rig.cores.getValue(a)
            core.nextCallId = 50
            core.send(snapshot(id = 1, state = CallState.Active, answered = true))
            awaitTrue("the first call") { phone.calls.value.size == 1 }
            val first = phone.calls.value.single()
            val scope = kotlinx.coroutines.CoroutineScope(Dispatchers.Unconfined)
            val phoneIn = CountDownLatch(1)
            val bridgeIn = CountDownLatch(1)
            val done = CountDownLatch(2)
            val calls = java.util.concurrent.atomic.AtomicBoolean()
            val modes = java.util.concurrent.atomic.AtomicBoolean()
            // On the phone's thread, under its lock: app code that sends a Bridge command (Phone lock, then Accounts lock).
            scope.launch {
                phone.calls.collect {
                    if (it.size == 2 && calls.compareAndSet(false, true)) {
                        phoneIn.countDown()
                        bridgeIn.await(3, java.util.concurrent.TimeUnit.SECONDS)
                        accounts.hold(first)
                        done.countDown()
                    }
                }
            }
            // On the thread that sends the events: app code that starts a call (Accounts lock, then Phone lock, when sent
            // under the lock).
            scope.launch {
                accounts.events.collect {
                    if (it is AccountEvent.ModeChanged && modes.compareAndSet(false, true)) {
                        bridgeIn.countDown()
                        phoneIn.await(3, java.util.concurrent.TimeUnit.SECONDS)
                        phone.startCall("sip:2003@test")
                        done.countDown()
                    }
                }
            }
            // The mode first: it is handled in the phone's order, so behind the call it would wait for the collector.
            rig.bridge.emitMode(100L, 3)
            core.send(snapshot(id = 2))

            val finished = done.await(10, java.util.concurrent.TimeUnit.SECONDS)
            val stuck = java.lang.management.ManagementFactory.getThreadMXBean().findDeadlockedThreads()
            scope.cancel()
            assertTrue("deadlocked threads: " + (stuck?.size ?: 0), stuck == null)
            assertTrue("a collector never finished", finished)
        }
    }

    @Test
    fun aKeptModeOfACallThatEndedWhileItsPhoneStartedItIsNeverSentAfterTheEndedEvent() = runTest {
        repeat(200) {
            val rig = rig(a, phoneDispatcher = Dispatchers.Default)
            val core = rig.cores.getValue(a)
            val scope = kotlinx.coroutines.CoroutineScope(Dispatchers.Unconfined)
            rig.accounts.add(a)
            rig.bridge.emitMode(100L, 2) // kept: the phone has no call yet
            val events = listen(rig.accounts, scope)
            // The Core ends the call while startCall is still returning: the end races the mode that startCall announces.
            core.duringDial = { id ->
                core.send(snapshot(id = id, direction = Direction.Outgoing, state = CallState.Active, answered = true))
                core.send(snapshot(id = id, direction = Direction.Outgoing, state = CallState.Ended(end(CallEndKind.RemoteHangup)), answered = true))
            }
            val call = rig.accounts.startCall(a, "sip:2003@test", false)
            awaitTrue("the ended state") { call.state.value is CallState.Ended }
            awaitTrue("the ended event") { "ended" in order(events, call) }
            Thread.sleep(2)
            val names = order(events, call)
            assertEquals("an event follows the end: $names", "ended", names.last())
            scope.cancel()
        }
    }

    @Test
    fun aLateModeAfterRemoveDoesNotReachTheNextPhoneWithTheSameKey() = runTest {
        val gate = kotlinx.coroutines.CompletableDeferred<Unit>()
        val rig = rig(a, b, gatedUser = a, gate = gate)
        rig.cores.getValue(b).phoneKey = 100L
        rig.accounts.add(a)
        val removing = launch(UnconfinedTestDispatcher(testScheduler)) { rig.accounts.remove(a) }
        rig.bridge.emitMode(100L, 3) // a's phone is stopping: the Core's late mode
        gate.complete(Unit)
        removing.join()
        rig.accounts.add(b)
        rig.cores.getValue(b).send(snapshot(id = 1, state = CallState.Active, answered = true))
        assertEquals(Accounts.Mode.Idle, rig.accounts.phones.value[0].calls.value.single().mode.value)
    }

    @Test
    fun aStalledCollectorDoesNotMakeAnEarlierCallEventLookEnded() = runTest {
        val rig = rig(a, phoneDispatcher = Dispatchers.Default)
        val scope = kotlinx.coroutines.CoroutineScope(Dispatchers.Unconfined)
        rig.accounts.add(a)
        val before = listen(rig.accounts, scope)
        rig.cores.getValue(a).send(snapshot(id = 1, state = CallState.Active, answered = true))
        // Its event, not only the call: an event that is still to be sent would be the first one collected below.
        awaitTrue("the call's event") { before.isNotEmpty() }
        val call = rig.accounts.phones.value[0].calls.value.single()
        val recorded = java.util.concurrent.CopyOnWriteArrayList<CallEvent>()
        val stalled = CountDownLatch(1)
        val release = CountDownLatch(1)
        val first = java.util.concurrent.atomic.AtomicBoolean()
        scope.launch {
            rig.accounts.events.collect { event ->
                if (first.compareAndSet(false, true)) {
                    stalled.countDown()
                    release.await(10, java.util.concurrent.TimeUnit.SECONDS)
                }
                callEventOf(event)?.let { recorded += it }
            }
        }
        val mode = Thread { rig.bridge.emitMode(100L, 3) }.also { it.isDaemon = true; it.start() }
        assertTrue(stalled.await(5, java.util.concurrent.TimeUnit.SECONDS)) // the collector holds the drainer
        rig.cores.getValue(a).send(snapshot(id = 1, state = CallState.Active, held = true, answered = true))
        rig.cores.getValue(a).send(snapshot(id = 1, state = CallState.Ended(end(CallEndKind.RemoteHangup)), answered = true))
        awaitTrue("the ended state") { call.state.value is CallState.Ended }
        release.countDown()
        mode.join(5000)
        awaitTrue("four events") { recorded.size == 4 }

        // [mode:Merged, call, mode:Idle, ended]: the second event arrived after Ended was set, and is still not the ended one.
        assertEquals(listOf(false, false, false, true), recorded.map { it.ended })
        assertEquals(listOf(true, false, true, false), recorded.map { it.mode })
        assertEquals(null, callEndBreach("a", recorded, setOf(1L), emptyList()))
        scope.cancel()
    }

    @Test
    fun anErrorInTheQueueDoesNotStrandWhatIsQueuedAfterItAndIsStillReported() = runTest {
        val rig = rig(a)
        val inside = CountDownLatch(1)
        val release = CountDownLatch(1)
        val ran = java.util.concurrent.atomic.AtomicBoolean()
        var thrown: Throwable? = null
        val drainer = Thread {
            try {
                rig.accounts.post { inside.countDown(); release.await(5, java.util.concurrent.TimeUnit.SECONDS); error("internal") }
            } catch (t: Throwable) {
                thrown = t
            }
        }.also { it.isDaemon = true; it.start() }
        assertTrue(inside.await(5, java.util.concurrent.TimeUnit.SECONDS))
        rig.accounts.post { ran.set(true) } // queued behind the failing action: the drainer is busy
        release.countDown()
        drainer.join(5000)
        assertTrue("what was queued behind the error never ran", ran.get())
        assertEquals("internal", thrown?.message)
        // and the next decision still drains
        val again = java.util.concurrent.atomic.AtomicBoolean()
        rig.accounts.post { again.set(true) }
        assertTrue(again.get())
    }

    @Test
    fun aKeptModeOfAPhoneThatTookTheKeyOfAPhoneBeingRemovedIsNotLost() = runTest {
        val gate = kotlinx.coroutines.CompletableDeferred<Unit>()
        val rig = rig(a, b, gatedUser = a, gate = gate)
        rig.cores.getValue(b).phoneKey = 100L // the Core freed a's pointer and gave it to b before a's stop returned
        rig.accounts.add(a)
        val removing = launch(UnconfinedTestDispatcher(testScheduler)) { rig.accounts.remove(a) }
        rig.accounts.add(b)
        rig.bridge.emitMode(100L, 3)
        gate.complete(Unit)
        removing.join()
        rig.cores.getValue(b).send(snapshot(id = 1, state = CallState.Active, answered = true))
        assertEquals(Accounts.Mode.Merged, rig.accounts.phones.value[0].calls.value.single().mode.value)
    }

    @Test
    fun aWriteMadeFromAStateReadBeforeTheCloseFailsEvenWhenTheCloseChangedNoMode() {
        // The ABA case: the publisher read Idle/open, the close wrote Idle (no change of mode), the publisher then writes.
        val cell = ModeCell()
        val seen = cell.read()
        cell.close()
        assertTrue("a write followed the closing one", !cell.tryWrite(seen, Accounts.Mode.Private))
        assertEquals(Accounts.Mode.Idle, cell.flow.value)
        cell.publish(Accounts.Mode.Merged)
        assertEquals(Accounts.Mode.Idle, cell.flow.value)
    }

    @Test
    fun aModeFlowHasStateFlowSemantics() = runTest {
        val cell = ModeCell()
        val got = java.util.concurrent.CopyOnWriteArrayList<Accounts.Mode>()
        val scope = kotlinx.coroutines.CoroutineScope(Dispatchers.Unconfined)
        scope.launch { cell.flow.collect { got += it } }
        cell.publish(Accounts.Mode.Merged)
        cell.publish(Accounts.Mode.Merged) // no duplicate
        cell.publish(Accounts.Mode.Private)
        cell.close() // Idle, once
        cell.close()
        assertEquals(listOf(Accounts.Mode.Idle, Accounts.Mode.Merged, Accounts.Mode.Private, Accounts.Mode.Idle), got.toList())
        assertEquals(listOf(Accounts.Mode.Idle), cell.flow.replayCache)
        assertEquals(Accounts.Mode.Idle, cell.flow.first())
        scope.cancel()
    }

    @Test
    fun aBlockedModeCollectorDoesNotStopAnotherThreadPublishingOrClosingTheMode() {
        repeat(20) {
            val cell = ModeCell()
            val scope = kotlinx.coroutines.CoroutineScope(Dispatchers.Unconfined)
            val inside = CountDownLatch(1)
            val release = CountDownLatch(1)
            scope.launch {
                cell.flow.collect {
                    if (it == Accounts.Mode.Private) {
                        inside.countDown()
                        release.await(10, java.util.concurrent.TimeUnit.SECONDS)
                    }
                }
            }
            val blocked = Thread { cell.publish(Accounts.Mode.Private) }.also { it.isDaemon = true; it.start() }
            assertTrue(inside.await(5, java.util.concurrent.TimeUnit.SECONDS))
            val other = Thread {
                cell.publish(Accounts.Mode.Merged)
                cell.close()
            }.also { it.isDaemon = true; it.start() }
            other.join(3000)
            val finished = !other.isAlive
            release.countDown()
            blocked.join(5000)
            scope.cancel()
            assertTrue("a thread waited for a collector that was blocked", finished)
            assertEquals(Accounts.Mode.Idle, cell.flow.value)
        }
    }

    @Test
    fun noSdkLockIsHeldWhileAModeCollectorOrAnEventsCollectorRuns() = runTest {
        val rig = rig(a, phoneDispatcher = Dispatchers.Default)
        val scope = kotlinx.coroutines.CoroutineScope(Dispatchers.Unconfined)
        val phone = rig.accounts.add(a)
        rig.cores.getValue(a).send(snapshot(id = 1, state = CallState.Active, answered = true))
        awaitTrue("the call") { phone.calls.value.size == 1 }
        val call = phone.calls.value.single()
        val held = java.util.concurrent.CopyOnWriteArrayList<String>()
        val modes = java.util.concurrent.CopyOnWriteArrayList<Accounts.Mode>()
        val events = java.util.concurrent.CopyOnWriteArrayList<AccountEvent>()
        scope.launch { call.mode.collect { modes += it; if (rig.accounts.holdsLock()) held += "mode " + it } }
        scope.launch { rig.accounts.events.collect { events += it; if (rig.accounts.holdsLock()) held += "event " + it } }
        scope.launch { call.state.collect { if (rig.accounts.holdsLock()) held += "state " + it } }
        rig.bridge.emitMode(100L, 3)
        rig.bridge.emitMode(100L, 2)
        // Before the end: that makes the mode flow idle for good, and a mode not shown yet is then never shown.
        awaitTrue("the modes") { Accounts.Mode.Private in modes }
        rig.cores.getValue(a).send(snapshot(id = 1, state = CallState.Ended(end(CallEndKind.RemoteHangup)), answered = true))
        awaitTrue("the ended event") { "ended" in order(events, call) }
        rig.accounts.stop()
        scope.cancel()
        assertEquals(emptyList<String>(), held.toList())
    }

    @Test
    fun aPhonesCollectorAndACallsCollectorCannotDeadlockTheAccountsAndPhoneLocks() = runTest {
        repeat(20) {
            val rig = rig(a, b, phoneDispatcher = Dispatchers.Default)
            val accounts = rig.accounts
            val phoneA = accounts.add(a)
            val core = rig.cores.getValue(a)
            core.nextCallId = 50
            core.send(snapshot(id = 1, state = CallState.Active, answered = true))
            awaitTrue("the first call") { phoneA.calls.value.size == 1 }
            val first = phoneA.calls.value.single()
            val scope = kotlinx.coroutines.CoroutineScope(Dispatchers.Unconfined)
            val phoneIn = CountDownLatch(1)
            val addIn = CountDownLatch(1)
            val done = CountDownLatch(2)
            val calls = java.util.concurrent.atomic.AtomicBoolean()
            val listed = java.util.concurrent.atomic.AtomicBoolean()
            // On the phone's thread, under the phone's lock: app code that sends a Bridge command.
            scope.launch {
                phoneA.calls.collect {
                    if (it.size == 2 && calls.compareAndSet(false, true)) {
                        phoneIn.countDown()
                        addIn.await(3, java.util.concurrent.TimeUnit.SECONDS)
                        accounts.hold(first)
                        done.countDown()
                    }
                }
            }
            // On the thread that calls add: app code that starts a call on another phone.
            scope.launch {
                accounts.phones.collect {
                    if (it.size == 2 && listed.compareAndSet(false, true)) {
                        addIn.countDown()
                        phoneIn.await(3, java.util.concurrent.TimeUnit.SECONDS)
                        phoneA.startCall("sip:2003@test")
                        done.countDown()
                    }
                }
            }
            val adding = Thread { accounts.add(b) }.also { it.isDaemon = true }
            core.send(snapshot(id = 2))
            adding.start()

            val finished = done.await(10, java.util.concurrent.TimeUnit.SECONDS)
            val stuck = java.lang.management.ManagementFactory.getThreadMXBean().findDeadlockedThreads()
            scope.cancel()
            assertTrue("deadlocked threads: " + (stuck?.size ?: 0), stuck == null)
            assertTrue("a collector never finished", finished)
        }
    }

    @Test
    fun theAccountIsListedWhenAddReturnsAndNotListedWhenRemoveOrStopReturnsEvenWhileAnotherThreadDrains() = runTest {
        val rig = rig(a, b)
        val scope = kotlinx.coroutines.CoroutineScope(Dispatchers.Unconfined)
        rig.accounts.add(a)
        rig.cores.getValue(a).send(snapshot(id = 1, state = CallState.Active, answered = true))
        val stalled = CountDownLatch(1)
        val release = CountDownLatch(1)
        scope.launch {
            rig.accounts.events.collect {
                stalled.countDown()
                release.await(10, java.util.concurrent.TimeUnit.SECONDS)
            }
        }
        val drainer = Thread { rig.bridge.emitMode(100L, 3) }.also { it.isDaemon = true; it.start() }
        assertTrue(stalled.await(5, java.util.concurrent.TimeUnit.SECONDS)) // another thread is draining, blocked in a collector

        rig.accounts.add(b)
        assertEquals(listOf(a, b), rig.accounts.list.value)
        assertEquals(2, rig.accounts.phones.value.size)
        rig.accounts.remove(a)
        assertEquals(listOf(b), rig.accounts.list.value)
        rig.accounts.stop()
        assertEquals(emptyList<Account>(), rig.accounts.list.value)
        assertEquals(0, rig.accounts.phones.value.size)
        release.countDown()
        drainer.join(5000)
        scope.cancel()
    }

    @Test
    fun theFirstEventOfAPhoneComesAfterItIsListed() = runTest {
        val rig = rig(a)
        val listedAtEvent = java.util.concurrent.CopyOnWriteArrayList<Boolean>()
        val scope = kotlinx.coroutines.CoroutineScope(Dispatchers.Unconfined)
        scope.launch {
            rig.accounts.events.collect {
                if (it is AccountEvent.RegistrationChanged) listedAtEvent += (a in rig.accounts.list.value)
            }
        }
        // The Core's first event is waiting before the phone starts: it is handled inside the phone's constructor.
        rig.cores.getValue(a).send(CoreEvent.RegistrationChanged(Registration.Registered(60)))
        rig.accounts.add(a)
        assertEquals(listOf(true), listedAtEvent.toList())
        scope.cancel()
    }

    @Test
    fun aKeptModeIsNotErasedByARemovalThatFinishesWhileTheNewPhoneIsBeingAdded() = runTest {
        val gate = kotlinx.coroutines.CompletableDeferred<Unit>()
        val rig = rig(a, b, gatedUser = a, gate = gate)
        rig.cores.getValue(b).phoneKey = 100L
        rig.accounts.add(a)
        val removing = launch(UnconfinedTestDispatcher(testScheduler)) { rig.accounts.remove(a) }
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) {
            rig.accounts.events.collect {
                if (it is AccountEvent.RegistrationChanged && it.account == b) {
                    rig.bridge.emitMode(100L, 3) // b's first mode, in the middle of add(b) ...
                    gate.complete(Unit) // ... and a's removal ends there
                }
            }
        }
        rig.cores.getValue(b).send(CoreEvent.RegistrationChanged(Registration.Registered(60)))
        rig.accounts.add(b)
        removing.join()
        rig.cores.getValue(b).send(snapshot(id = 1, state = CallState.Active, answered = true))
        assertEquals(Accounts.Mode.Merged, rig.accounts.phones.value[0].calls.value.single().mode.value)
    }

    @Test
    fun anOlderListingNeverReplacesANewerOneWhicheverThreadWritesLast() {
        val cell = ListCell()
        fun listing(version: Long, vararg users: Account) = ListCell.Snapshot(version, users.toList(), emptyList())
        val v0 = cell.read()
        val v1 = listing(1, a)
        val v2 = listing(2, a, b)
        // Thread X decided v1 and read the cell (v0); thread Y decided v2 and wrote it; X then writes: it must not.
        cell.publish(v2)
        assertTrue("a stale write succeeded", !cell.tryWrite(v0, v1))
        assertTrue("an older listing replaced a newer one", !cell.tryWrite(cell.read(), v1))
        cell.publish(v1)
        assertEquals(listOf(a, b), cell.accounts.value)
        // The same through the version only: the cell is back at an equal list (the ABA case).
        val back = listing(3, a, b)
        val seen = cell.read()
        cell.publish(listing(4, a))
        cell.publish(listing(5, a, b))
        assertTrue("a write from a state read before two changes succeeded", !cell.tryWrite(seen, back))
        assertEquals(5L, cell.read().version)
    }

    @Test
    fun aListFlowHasStateFlowSemanticsAndEachListOnce() = runTest {
        val cell = ListCell()
        val got = java.util.concurrent.CopyOnWriteArrayList<List<Account>>()
        val scope = kotlinx.coroutines.CoroutineScope(Dispatchers.Unconfined)
        scope.launch { cell.accounts.collect { got += it } }
        cell.publish(ListCell.Snapshot(1, listOf(a), emptyList()))
        cell.publish(ListCell.Snapshot(2, listOf(a), emptyList())) // same list, newer version: not emitted again
        cell.publish(ListCell.Snapshot(3, listOf(a, b), emptyList()))
        assertEquals(listOf(emptyList(), listOf(a), listOf(a, b)), got.toList())
        assertEquals(listOf(a, b), cell.accounts.value)
        assertEquals(listOf(listOf(a, b)), cell.accounts.replayCache)
        scope.cancel()
    }

    @Test
    fun theRunnersEndCheckFindsAnyEventOfACallAfterItsEndedEvent() {
        val check = ::callEndBreach
        fun ev(id: Long, mode: Boolean, ended: Boolean = false) = CallEvent(id, mode, ended)
        val ok = listOf(ev(1, false), ev(1, true), ev(1, false, ended = true))
        assertEquals(null, check("a", ok, setOf(1L), emptyList()))
        val modeAfter = listOf(ev(1, false), ev(1, false, ended = true), ev(1, true))
        assertTrue(check("a", modeAfter, setOf(1L), emptyList())!!.contains("follows its ended event"))
        val modeThenCall = listOf(ev(1, false, ended = true), ev(1, true), ev(1, false))
        assertTrue(check("a", modeThenCall, setOf(1L), emptyList())!!.contains("follows its ended event"))
        val otherCall = listOf(ev(1, false, ended = true), ev(2, true), ev(2, false))
        assertEquals(null, check("a", otherCall, setOf(1L), emptyList()))
        assertTrue(check("a", ok, setOf(1L), listOf(1L))!!.contains("mode is not idle"))
        assertEquals(null, check("a", listOf(ev(1, false), ev(1, true)), emptySet(), emptyList()))
    }

    @Test
    fun aModeThatComesBeforeTheCallIsKeptAndAppliedWhenACallBecomesActive() = runTest {
        val rig = rig(a)
        rig.accounts.add(a)
        rig.bridge.emitMode(100L, 3)
        rig.cores.getValue(a).send(snapshot(id = 1))
        val ringing = rig.accounts.phones.value[0].calls.value.single()
        assertEquals(Accounts.Mode.Idle, ringing.mode.value)
        val seen = collect(rig.accounts)
        rig.cores.getValue(a).send(snapshot(id = 1, state = CallState.Active, answered = true))
        assertEquals(Accounts.Mode.Merged, ringing.mode.value)
        // The app is told when the kept mode takes effect: it saw no ModeChanged before.
        assertEquals(listOf(Accounts.Mode.Merged), seen.filterIsInstance<AccountEvent.ModeChanged>().map { it.mode })
    }

    @Test
    fun aModeIsDroppedWhenItsPhoneIsRemoved() = runTest {
        // b's phone gets the key a's had, as the Core may reuse a freed pointer.
        val rig = rig(a, b)
        rig.cores.getValue(b).phoneKey = 100L
        rig.accounts.add(a)
        rig.bridge.emitMode(100L, 3)
        rig.accounts.remove(a)
        rig.accounts.add(b)
        rig.cores.getValue(b).send(snapshot(id = 1, state = CallState.Active, answered = true))
        assertEquals(Accounts.Mode.Idle, rig.accounts.phones.value[0].calls.value.single().mode.value)
    }

    @Test
    fun aRingingCallGivesOneIncomingThenOneCallEventPerChangeAndNoEventIsDropped() = runTest {
        val rig = rig(a, b)
        val slow = mutableListOf<AccountEvent>()
        // A collector that has not run yet while 1000 events arrive: nothing may be dropped for it.
        val collector = launch(StandardTestDispatcher(testScheduler)) { rig.accounts.events.collect { slow += it } }
        testScheduler.runCurrent()
        rig.accounts.add(a)
        rig.accounts.add(b)
        rig.cores.getValue(a).send(snapshot(id = 1))
        rig.cores.getValue(a).send(snapshot(id = 1, state = CallState.Active, answered = true))
        repeat(499) { rig.cores.getValue(a).send(CoreEvent.RegistrationChanged(Registration.Registered(it))) }
        repeat(500) { rig.cores.getValue(b).send(CoreEvent.RegistrationChanged(Registration.Registered(it))) }
        testScheduler.advanceUntilIdle()
        collector.cancel()

        assertEquals(1001, slow.size)
        assertEquals(1, slow.filterIsInstance<AccountEvent.Incoming>().size)
        val ofCall = slow.filter { it is AccountEvent.Incoming || it is AccountEvent.CallChanged }
        assertEquals(listOf("Incoming", "CallChanged"), ofCall.map { it::class.simpleName })
        assertEquals(499, slow.filterIsInstance<AccountEvent.RegistrationChanged>().count { it.account == a })
        assertEquals(500, slow.filterIsInstance<AccountEvent.RegistrationChanged>().count { it.account == b })
    }

    private fun refused(command: () -> Unit): PhoneError = assertThrows(PhoneException::class.java) { command() }.error

    private fun Rig.active(account: Account, id: Long): Call {
        cores.getValue(account).send(snapshot(id = id, state = CallState.Active, answered = true))
        return accounts.phones.value.single { it.account == account }.calls.value.single { it.id == id }
    }

    private fun Rig.ended(account: Account, id: Long) = cores.getValue(account)
        .send(snapshot(id = id, state = CallState.Ended(end(CallEndKind.RemoteHangup)), answered = true))

    // R9

    @Test
    fun aCommandOnAnEndedCallIsNoSuchCallAndDoesNotReachTheNextCallOfItsPhone() = runTest {
        val rig = rig(a, b)
        rig.accounts.add(a)
        rig.accounts.add(b)
        val other = rig.active(b, 1)
        val old = rig.active(a, 1)
        rig.ended(a, 1)
        rig.active(a, 2)

        for (command in listOf<() -> Unit>(
            { rig.accounts.focus(old) },
            { rig.accounts.hold(old) },
            { rig.accounts.split(old) },
            { rig.accounts.merge(listOf(other, old)) },
        )) {
            assertEquals(PhoneError.NoSuchCall, refused(command))
        }
        assertEquals(emptyList<String>(), rig.bridge.commands.toList())
    }

    @Test
    fun mergeWithOneEndedCallAmongGoodOnesChangesNothingWhereverItStands() = runTest {
        val c = Account("2004", "pw", "test")
        val rig = rig(a, b, c)
        listOf(a, b, c).forEach { rig.accounts.add(it) }
        val good = listOf(rig.active(a, 1), rig.active(b, 1))
        val old = rig.active(c, 1)
        rig.ended(c, 1)
        rig.active(c, 2)

        for (calls in listOf(good + old, listOf(old) + good, listOf(good[0], old, good[1]))) {
            assertEquals(PhoneError.NoSuchCall, refused { rig.accounts.merge(calls) })
        }
        assertEquals(emptyList<String>(), rig.bridge.commands.toList())
    }

    @Test
    fun aCallOfARemovedPhoneIsNoSuchCallOnThePhoneAddedAgain() = runTest {
        val bridge = FakeBridgeCore()
        val cores = ArrayList<FakeCore>()
        val accounts = Accounts(
            MediaOptions.Custom, null, bridge,
            { _, _ -> FakeCore().also { it.phoneKey = 100L; cores += it } },
            UnconfinedTestDispatcher(testScheduler),
        )
        for (endFirst in listOf(true, false)) {
            val phone = accounts.add(a)
            cores.last().send(snapshot(id = 1, state = CallState.Active, answered = true))
            val old = phone.calls.value.single()
            if (endFirst) {
                cores.last().send(snapshot(id = 1, state = CallState.Ended(end(CallEndKind.RemoteHangup)), answered = true))
            }
            accounts.remove(a)
            val again = accounts.add(a)
            cores.last().send(snapshot(id = 1, state = CallState.Active, answered = true))

            assertEquals(PhoneError.NoSuchCall, refused { accounts.focus(old) })
            assertEquals(PhoneError.NoSuchCall, refused { accounts.hold(old) })
            assertEquals(emptyList<String>(), bridge.commands.toList())
            accounts.focus(again.calls.value.single())
            assertEquals(listOf("focus 100"), bridge.commands.toList())
            bridge.commands.clear()
            accounts.remove(a)
        }
    }

    @Test
    fun theCurrentCallIsTheNewestActiveOneElseTheNewestThatHasNotEnded() = runTest {
        fun ringing(id: Long) = snapshot(id = id)
        fun calling(id: Long) = snapshot(id = id, direction = Direction.Outgoing, state = CallState.Calling)
        fun active(id: Long) = snapshot(id = id, state = CallState.Active, answered = true)
        class Case(val name: String, val calls: List<org.wisesip.internal.CallSnapshot>, val current: Long)
        for (case in listOf(
            Case("two active", listOf(active(1), active(2)), 2),
            Case("active, then ringing", listOf(active(1), ringing(2)), 1),
            Case("active, then calling", listOf(active(1), calling(2)), 1),
            Case("calling, then ringing", listOf(calling(1), ringing(2)), 2),
            Case("ringing, then calling", listOf(ringing(1), calling(2)), 2),
            Case("ringing, then active", listOf(ringing(1), active(2)), 2),
        )) {
            val rig = rig(a)
            val phone = rig.accounts.add(a)
            case.calls.forEach { rig.cores.getValue(a).send(it) }
            for (call in phone.calls.value) {
                rig.bridge.commands.clear()
                if (call.id == case.current) {
                    rig.accounts.focus(call)
                    assertEquals(case.name, listOf("focus 100"), rig.bridge.commands.toList())
                } else {
                    assertEquals(case.name, PhoneError.NoSuchCall, refused { rig.accounts.focus(call) })
                    assertEquals(case.name, emptyList<String>(), rig.bridge.commands.toList())
                }
            }
        }
    }

    @Test
    fun aCurrentCallThatIsNotActiveYetIsForTheCoreToRefuse() = runTest {
        for (state in listOf(CallState.Incoming, CallState.Calling, CallState.Ringing)) {
            val rig = rig(a)
            val phone = rig.accounts.add(a)
            val direction = if (state == CallState.Incoming) Direction.Incoming else Direction.Outgoing
            rig.cores.getValue(a).send(snapshot(id = 1, direction = direction, state = state))
            rig.bridge.refuseWith = PhoneError.WrongState
            assertEquals(PhoneError.WrongState, refused { rig.accounts.focus(phone.calls.value.single()) })
            assertEquals(listOf("focus 100"), rig.bridge.commands.toList())
        }
    }

    @Test
    fun aCallOfARemovedPhoneIsNoSuchCallAlsoWhenItsAccountIsNotAddedAgain() = runTest {
        for (endComes in listOf(true, false)) {
            val rig = rig(a, b)
            rig.accounts.add(a)
            rig.accounts.add(b)
            val call = rig.active(a, 1)
            val other = rig.active(b, 1)
            if (endComes) rig.ended(a, 1)
            rig.accounts.remove(a)

            assertEquals(PhoneError.NoSuchCall, refused { rig.accounts.focus(call) })
            assertEquals(PhoneError.NoSuchCall, refused { rig.accounts.merge(listOf(other, call)) })
            assertEquals(emptyList<String>(), rig.bridge.commands.toList())
            // An account that is not in the list is still an invalid argument.
            assertEquals(PhoneError.InvalidArgument, refused { rig.accounts.startCall(a, "2003") })
            assertEquals(PhoneError.InvalidArgument, runCatching { rig.accounts.dial(a, "2003") }.exceptionOrNull().let { (it as PhoneException).error })
        }
    }

    @Test
    fun aCallThatNeverBelongedToTheseAccountsIsInvalidArgumentAndReachesNoNativeCall() = runTest {
        val rig = rig(a, b)
        rig.accounts.add(a)
        val good = rig.active(a, 1)
        val others = rig(a, b) // other Accounts with the same accounts
        others.accounts.add(a)
        others.accounts.add(b)
        val plainCore = FakeCore()
        val plain = Phone(MediaOptions.Custom, null, plainCore, UnconfinedTestDispatcher(testScheduler), a)
        plainCore.send(snapshot(id = 1, state = CallState.Active, answered = true))
        val strangers = listOf(others.active(a, 1), others.active(b, 1), plain.calls.value.single())

        for (ended in listOf(false, true)) {
            if (ended) {
                others.ended(a, 1)
                others.ended(b, 1)
                plainCore.send(snapshot(id = 1, state = CallState.Ended(end(CallEndKind.RemoteHangup)), answered = true))
            }
            for (stranger in strangers) {
                assertEquals(PhoneError.InvalidArgument, refused { rig.accounts.focus(stranger) })
                assertEquals(PhoneError.InvalidArgument, refused { rig.accounts.hold(stranger) })
                assertEquals(PhoneError.InvalidArgument, refused { rig.accounts.split(stranger) })
                assertEquals(PhoneError.InvalidArgument, refused { rig.accounts.merge(listOf(good, stranger)) })
            }
        }
        assertEquals(emptyList<String>(), rig.bridge.commands.toList())
    }

    @Test
    fun stoppedComesBeforeNoSuchCallOnceTheAccountsStopHasBegun() = runTest {
        val gate = kotlinx.coroutines.CompletableDeferred<Unit>()
        val rig = rig(a, b, gatedUser = b, gate = gate)
        rig.accounts.add(a)
        rig.accounts.add(b)
        val removed = rig.active(a, 1)
        val ended = rig.active(b, 1)
        rig.ended(b, 1)
        rig.accounts.remove(a)
        val stopping = launch { rig.accounts.stop() }
        testScheduler.runCurrent()
        assertTrue(stopping.isActive) // begun, not finished
        for (call in listOf(removed, ended)) assertEquals(PhoneError.Stopped, refused { rig.accounts.focus(call) })
        assertEquals(emptyList<String>(), rig.bridge.commands.toList())
        gate.complete(Unit)
        stopping.join()
    }

    @Test
    fun aLiveIncomingCallIsCurrentWhenTheDialWithTheHigherIdHasEnded() = runTest {
        // The Core took the dial (call 6), but another call (5) came first: it ended the dial and left the incoming call.
        val rig = rig(a)
        val phone = rig.accounts.add(a)
        rig.cores.getValue(a).nextCallId = 6
        val dialled = rig.accounts.startCall(a, "2003", video = false)
        rig.cores.getValue(a).send(snapshot(id = 5))
        rig.cores.getValue(a).send(snapshot(id = 6, direction = Direction.Outgoing, state = CallState.Ended(end(CallEndKind.Busy))))
        val incoming = phone.calls.value.single()
        assertEquals(5L, incoming.id)

        rig.accounts.focus(incoming) // rings: for the Core to answer
        rig.cores.getValue(a).send(snapshot(id = 5, state = CallState.Active, answered = true))
        rig.accounts.hold(incoming)
        assertEquals(listOf("focus 100", "hold 100"), rig.bridge.commands.toList())
        assertEquals(PhoneError.NoSuchCall, refused { rig.accounts.focus(dialled) })
    }

    /** The Core's order is end, next call, its mode; the phone has handled none of them when the mode comes. */
    @Test
    fun theModeOfTheNextCallIsAppliedAfterTheEndThatTheCoreToldBeforeIt() = runTest {
        val rig = rig(a, phoneDispatcher = StandardTestDispatcher(testScheduler))
        val phone = rig.accounts.add(a)
        val core = rig.cores.getValue(a)
        core.send(snapshot(id = 1, state = CallState.Active, answered = true))
        rig.bridge.emitMode(100L, 2)
        testScheduler.advanceUntilIdle()
        testScheduler.runCurrent()
        val first = phone.calls.value.single()
        val events = collect(rig.accounts)
        testScheduler.runCurrent()

        core.send(snapshot(id = 1, state = CallState.Ended(end(CallEndKind.RemoteHangup)), answered = true))
        core.send(snapshot(id = 2, state = CallState.Active, answered = true))
        rig.bridge.emitMode(100L, 3)
        testScheduler.advanceUntilIdle()
        testScheduler.runCurrent()

        val second = phone.calls.value.single()
        assertEquals(2L, second.id)
        assertEquals(listOf("mode:Idle", "ended"), order(events, first))
        assertEquals(Accounts.Mode.Merged, second.mode.value)
        assertEquals(listOf("call", "mode:Merged"), order(events, second))
    }

    /** The kinds of calls that a routing command refuses; an earlier one's error comes first, wherever the calls stand. */
    private enum class Bad(val error: PhoneError) {
        Stranger(PhoneError.InvalidArgument),
        Stopped(PhoneError.Stopped),
        Removed(PhoneError.NoSuchCall),
        Ended(PhoneError.NoSuchCall),
        NotCurrent(PhoneError.NoSuchCall),
    }

    @Test
    fun theErrorOfAMergeDoesNotDependOnWhereItsCallsStand() = runTest {
        val c = Account("2004", "pw", "test")
        val d = Account("2005", "pw", "test")
        val e = Account("2006", "pw", "test")
        val rig = rig(a, b, c, d, e)
        val (_, stoppedPhone) = listOf(a, b, c, d, e).map { rig.accounts.add(it) }
        val good = rig.active(a, 1)
        val others = rig(a)
        others.accounts.add(a)
        val calls = mapOf(
            Bad.Stranger to others.active(a, 1),
            Bad.Stopped to rig.active(b, 1),
            Bad.Removed to rig.active(c, 1),
            Bad.Ended to rig.active(d, 1),
            Bad.NotCurrent to rig.active(e, 1),
        )
        rig.active(e, 2)
        rig.ended(d, 1)
        stoppedPhone.stop()
        rig.accounts.remove(c)

        fun <T> orders(items: List<T>): List<List<T>> =
            if (items.size < 2) listOf(items) else items.flatMap { first -> orders(items - first).map { listOf(first) + it } }
        for (one in Bad.entries) {
            assertEquals("$one alone", one.error, refused { rig.accounts.focus(calls.getValue(one)) })
            for (two in Bad.entries) {
                val kinds = listOf(one, two).distinct()
                for (order in orders(kinds.map { calls.getValue(it) } + good)) {
                    val places = order.map { call -> calls.entries.firstOrNull { it.value === call }?.key ?: "good" }
                    assertEquals("$places", kinds.min().error, refused { rig.accounts.merge(order) })
                }
            }
        }
        // Every set of bad calls, in every order, with a good one; the Core's own errors follow the SDK's.
        rig.bridge.refuseWith = PhoneError.WrongState
        for (bits in 1 until (1 shl Bad.entries.size)) {
            val kinds = Bad.entries.filter { bits and (1 shl it.ordinal) != 0 }
            for (order in orders(kinds.map { calls.getValue(it) } + good)) {
                assertEquals("$kinds", kinds.min().error, refused { rig.accounts.merge(order) })
            }
        }
        assertEquals(emptyList<String>(), rig.bridge.commands.toList())
        assertEquals(PhoneError.WrongState, refused { rig.accounts.merge(listOf(good, good)) })

        // After the stop of the accounts every call is refused as stopped, also a stranger's.
        rig.bridge.refuseWith = null
        rig.accounts.stop()
        for ((kind, call) in calls) {
            for (order in orders(listOf(call, good))) assertEquals("$kind", PhoneError.Stopped, refused { rig.accounts.merge(order) })
        }
    }

    @Test
    fun everyRoutingCommandNamesTheCallsThatTheAppNamedAlsoTwiceAndForAHeldCall() = runTest {
        val rig = rig(a, b)
        rig.accounts.add(a)
        rig.accounts.add(b)
        val one = rig.active(a, 7)
        val two = rig.active(b, 9)
        rig.bridge.emitMode(100L, 1) // held already: the Core decides what a hold does then
        rig.accounts.hold(one)
        rig.accounts.focus(two)
        rig.accounts.split(two)
        rig.accounts.merge(listOf(one, two, one))
        assertEquals(listOf("hold 100:7", "focus 101:9", "split 101:9", "merge 100:7,101:9,100:7"), rig.bridge.named.toList())
        rig.bridge.refuseWith = PhoneError.NoSuchCall
        assertEquals(PhoneError.NoSuchCall, refused { rig.accounts.hold(one) })
        assertEquals("the SDK took the refusal for the call's end", CallState.Active, one.state.value)
        assertEquals(Accounts.Mode.Held, one.mode.value)
    }

    @Test
    fun theIdleOfTheEndedCallThatComesWhenTheNextOneIsActiveIsIgnored() = runTest {
        for (modeBefore in listOf(true, false)) {
            val rig = rig(a)
            val phone = rig.accounts.add(a)
            val first = rig.active(a, 1)
            if (modeBefore) rig.bridge.emitMode(100L, 2) // a short call may have only its idle
            val events = collect(rig.accounts)
            rig.ended(a, 1)
            val second = rig.active(a, 2)
            rig.bridge.emitMode(100L, 0)
            assertEquals(listOf("call"), order(events, second))
            rig.bridge.emitMode(100L, 3)
            assertEquals(listOf("call", "mode:Merged"), order(events, second))
            assertEquals(Accounts.Mode.Merged, second.mode.value)
            assertEquals(if (modeBefore) listOf("mode:Idle", "ended") else listOf("ended"), order(events, first))
            assertEquals(listOf(second), phone.calls.value)
        }
    }

    @Test
    fun onlyTheNewestOfCoalescedModesComesAndTheEndStillGivesOneIdle() = runTest {
        val rig = rig(a)
        rig.accounts.add(a)
        val call = rig.active(a, 1)
        val events = collect(rig.accounts)
        rig.bridge.emitMode(100L, 3) // private and held came before it in the Core and were dropped
        rig.ended(a, 1)
        rig.bridge.emitMode(100L, 0)
        assertEquals(listOf("mode:Merged", "mode:Idle", "ended"), order(events, call))
    }

    @Test
    fun aModeIsOfTheAnsweredCallAlsoBesideADialThatTheCoreIsAboutToEnd() = runTest {
        // Another call came first: the dial (6) is listed before it, and its end has not come yet.
        val rig = rig(a)
        val phone = rig.accounts.add(a)
        rig.cores.getValue(a).nextCallId = 6
        val dialled = rig.accounts.startCall(a, "2003", video = false)
        rig.cores.getValue(a).send(snapshot(id = 5))
        rig.cores.getValue(a).send(snapshot(id = 5, state = CallState.Active, answered = true))
        val answered = phone.calls.value.single { it.id == 5L }
        val events = collect(rig.accounts)
        rig.bridge.emitMode(100L, 2)
        assertEquals(Accounts.Mode.Private, answered.mode.value)
        assertEquals(Accounts.Mode.Idle, dialled.mode.value)
        assertEquals(listOf("mode:Private"), order(events, answered))
        assertEquals(emptyList<String>(), order(events, dialled))
        assertEquals("the app's active call is what it was", dialled, phone.activeCall.value)
    }

    @Test
    fun thePictureCallbackOfTheCoreDoesNotWaitForTheLockThatACollectorOfThePhoneRunsUnder() = runTest {
        val inner = FakeCore()
        var onVideo: ((Long, Long) -> Unit)? = null
        val core = object : CoreBridge by inner {
            override var onVideo: ((call: Long, frame: Long) -> Unit)?
                get() = onVideo
                set(value) { onVideo = value }
        }
        val phone = Phone(MediaOptions.Custom, null, core, Dispatchers.Default)
        val scope = kotlinx.coroutines.CoroutineScope(Dispatchers.Unconfined)
        val inside = CountDownLatch(1)
        val release = CountDownLatch(1)
        scope.launch {
            phone.calls.collect {
                if (it.isNotEmpty()) {
                    inside.countDown()
                    release.await(10, java.util.concurrent.TimeUnit.SECONDS)
                }
            }
        }
        inner.send(snapshot(id = 1))
        assertTrue(inside.await(5, java.util.concurrent.TimeUnit.SECONDS))
        val picture = kotlin.concurrent.thread(isDaemon = true) { onVideo!!.invoke(99L, 0L) } // of a call that is not known
        picture.join(2_000)
        val waited = picture.isAlive
        release.countDown()
        scope.cancel()
        assertTrue("the Core's video thread waited for app code", !waited)
        phone.stop()
    }

    @Test
    fun noCollectorOfTheEventsRunsOnTheThreadThatStartsACall() = runTest {
        val rig = rig(a, phoneDispatcher = Dispatchers.Default)
        val scope = kotlinx.coroutines.CoroutineScope(Dispatchers.Unconfined)
        rig.accounts.add(a)
        val threads = java.util.concurrent.CopyOnWriteArrayList<Thread>()
        val modes = java.util.concurrent.CopyOnWriteArrayList<AccountEvent.ModeChanged>()
        scope.launch {
            rig.accounts.events.collect {
                threads += Thread.currentThread()
                if (it is AccountEvent.ModeChanged) modes += it
            }
        }
        rig.bridge.emitMode(100L, 2) // kept until there is a call, so startCall has an event to tell
        rig.cores.getValue(a).send(CoreEvent.RegistrationChanged(Registration.Registered(1)))
        awaitTrue("the event behind the mode") { threads.isNotEmpty() }
        val started = java.util.concurrent.atomic.AtomicReference<Call>()
        val core = Thread { started.set(rig.accounts.startCall(a, "2003", video = false)) }
        core.start()
        core.join(5_000)
        awaitTrue("the mode event") { modes.size == 1 }

        assertSame(started.get(), modes.single().call)
        assertEquals(Accounts.Mode.Private, started.get().mode.value)
        assertTrue("a collector ran on the thread that started the call", core !in threads)
        scope.cancel()
    }

    @Test
    fun noAppCodeRunsOnTheThreadThatDeliversAMode() = runTest {
        val rig = rig(a, phoneDispatcher = Dispatchers.Default)
        val scope = kotlinx.coroutines.CoroutineScope(Dispatchers.Unconfined)
        val phone = rig.accounts.add(a)
        rig.cores.getValue(a).send(snapshot(id = 1, state = CallState.Active, answered = true))
        awaitTrue("the call") { phone.calls.value.size == 1 }
        val threads = java.util.concurrent.CopyOnWriteArrayList<Thread>()
        val call = phone.calls.value.single()
        scope.launch { call.mode.collect { if (it != Accounts.Mode.Idle) threads += Thread.currentThread() } }
        scope.launch { rig.accounts.events.collect { if (it is AccountEvent.ModeChanged) threads += Thread.currentThread() } }
        val native = Thread { repeat(50) { rig.bridge.emitMode(100L, 2 + it % 2) } }
        native.start()
        native.join(5_000)
        awaitTrue("the modes") { threads.size == 100 }
        assertTrue("app code ran on the thread of on_mode", native !in threads)
        scope.cancel()
    }

    @Test
    fun aCollectorThatWaitsForTheStopOfThePhoneItsEventCameFromDoesNotBlockIt() = runTest {
        for (byMode in listOf(false, true)) {
            val rig = rig(a, phoneDispatcher = Dispatchers.Default)
            val scope = kotlinx.coroutines.CoroutineScope(Dispatchers.Unconfined)
            val phone = rig.accounts.add(a)
            val done = CountDownLatch(1)
            scope.launch {
                rig.accounts.events.collect {
                    if (if (byMode) it is AccountEvent.ModeChanged else it is AccountEvent.CallChanged) {
                        runBlocking { phone.stop() }
                        done.countDown()
                    }
                }
            }
            rig.cores.getValue(a).send(snapshot(id = 1, state = CallState.Active, answered = true))
            if (byMode) {
                awaitTrue("the call") { phone.calls.value.size == 1 }
                kotlin.concurrent.thread(isDaemon = true) { rig.bridge.emitMode(100L, 2) }
            }
            assertTrue("the stop waits for the collector that waits for it (by mode: $byMode)", done.await(5, java.util.concurrent.TimeUnit.SECONDS))
            scope.cancel()
        }
    }

    @Test
    fun aCallThatIsEndingIsNotCurrentBeforeItsEndedStateShowsAndDoesNotHideThePhonesOtherCall() = runTest {
        // On a real thread, so that the Unconfined collector runs between the two steps of the end.
        val rig = rig(a, phoneDispatcher = Dispatchers.Default)
        val scope = kotlinx.coroutines.CoroutineScope(Dispatchers.Unconfined)
        val phone = rig.accounts.add(a)
        val core = rig.cores.getValue(a)
        core.send(snapshot(id = 2, state = CallState.Active, answered = true)) // the first one, so it has the mode
        core.send(snapshot(id = 1, state = CallState.Active, answered = true))
        awaitTrue("the calls") { phone.calls.value.size == 2 }
        val (ending, other) = phone.calls.value
        rig.bridge.emitMode(100L, 2)
        awaitTrue("the mode") { ending.mode.value == Accounts.Mode.Private }
        assertEquals(PhoneError.NoSuchCall, refused { rig.accounts.focus(other) })

        val results = java.util.concurrent.CopyOnWriteArrayList<Any?>()
        scope.launch {
            ending.mode.collect {
                if (it == Accounts.Mode.Idle) {
                    results += ending.state.value
                    results += runCatching { rig.accounts.focus(ending) }.exceptionOrNull().let { e -> (e as? PhoneException)?.error }
                    results += runCatching { rig.accounts.hold(other) }.exceptionOrNull().let { e -> (e as? PhoneException)?.error }
                }
            }
        }
        core.send(snapshot(id = 2, state = CallState.Ended(end(CallEndKind.RemoteHangup)), answered = true))
        awaitTrue("the end") { results.size == 3 }
        scope.cancel()
        assertEquals(listOf<Any?>(CallState.Active, PhoneError.NoSuchCall, null), results.toList())
        assertEquals(listOf("hold 100"), rig.bridge.commands.toList())
    }

    // R12

    @Test
    fun routingACallOfAPhoneTheAppStoppedItselfIsStoppedAndReachesNoNativeCall() = runTest {
        for (endComes in listOf(true, false)) {
            val rig = rig(a, b)
            val phone = rig.accounts.add(a)
            rig.accounts.add(b)
            val call = rig.active(a, 1)
            val other = rig.active(b, 1)
            if (endComes) rig.ended(a, 1)
            phone.stop()

            for (command in listOf<() -> Unit>(
                { rig.accounts.focus(call) },
                { rig.accounts.hold(call) },
                { rig.accounts.split(call) },
                { rig.accounts.merge(listOf(other, call)) },
            )) {
                assertEquals(PhoneError.Stopped, refused(command))
            }
            assertEquals(emptyList<String>(), rig.bridge.commands.toList())
        }
    }

    @Test
    fun theModeOfAPhoneThatTookTheKeyOfAPhoneTheAppStoppedGoesToTheNewPhone() = runTest {
        val rig = rig(a, b)
        rig.cores.getValue(b).phoneKey = 100L // the Core freed a's pointer and gave it to b
        val stopped = rig.accounts.add(a)
        rig.active(a, 1)
        rig.ended(a, 1)
        stopped.stop()
        rig.accounts.add(b)
        val call = rig.active(b, 1)
        rig.bridge.emitMode(100L, 2)
        assertEquals(Accounts.Mode.Private, call.mode.value)

        rig.accounts.remove(a) // removing the stopped one takes nothing from the one that has the key now
        rig.bridge.emitMode(100L, 3)
        assertEquals(Accounts.Mode.Merged, call.mode.value)
    }

    // R10

    @Test
    fun anAccountIsItsUserAndDomainAndNothingElse() = runTest {
        val rig = rig(a, b)
        rig.accounts.add(a)
        rig.accounts.add(b)
        for (same in listOf(
            a.copy(password = "another"),
            a.copy(port = 5099),
            a.copy(transport = Transport.Tcp),
            a.copy(outboundProxy = "127.0.0.1:5099"),
        )) {
            assertEquals(PhoneError.InvalidArgument, refused { rig.accounts.add(same) })
            assertEquals(a, rig.accounts.startCall(same, "2003", video = false).account)
        }
        assertEquals(PhoneError.InvalidArgument, refused { rig.accounts.startCall(a.copy(domain = "other"), "2003") })
        rig.accounts.remove(a.copy(domain = "other"))
        assertEquals(listOf(a, b), rig.accounts.list.value)

        rig.accounts.remove(a.copy(password = "another", port = 5099))
        assertEquals(listOf(b), rig.accounts.list.value)
        assertTrue("stop" in rig.cores.getValue(a).commands)
    }

    // R11

    /** Collects until the stream ends; [done] is completed when it does. */
    private class Ending(val seen: MutableList<AccountEvent>, val done: kotlinx.coroutines.Job)

    private fun kotlinx.coroutines.test.TestScope.collectToTheEnd(accounts: Accounts, slow: Boolean = false): Ending {
        val seen = java.util.concurrent.CopyOnWriteArrayList<AccountEvent>()
        val dispatcher = if (slow) StandardTestDispatcher(testScheduler) else UnconfinedTestDispatcher(testScheduler)
        return Ending(seen, backgroundScope.launch(dispatcher) { accounts.events.collect { seen += it } })
    }

    @Test
    fun afterAStopTheListsAreEmptyAndTheEventStreamEndsAfterEverythingThatWasDecided() = runTest {
        val rig = rig(a)
        val prompt = collectToTheEnd(rig.accounts)
        val slow = collectToTheEnd(rig.accounts, slow = true)
        testScheduler.runCurrent()
        rig.accounts.add(a)
        val call = rig.active(a, 1)
        rig.bridge.emitMode(100L, 3)
        rig.ended(a, 1)
        assertTrue("the slow collector has not run", slow.seen.isEmpty())
        assertTrue(prompt.done.isActive)

        rig.accounts.stop()
        rig.bridge.emitMode(100L, 3) // nothing follows the end

        assertEquals(emptyList<Account>(), rig.accounts.list.value)
        assertEquals(emptyList<Phone>(), rig.accounts.phones.value)
        testScheduler.runCurrent() // advanceUntilIdle would not run the collectors: they are background work
        for (collector in listOf(prompt, slow)) {
            assertTrue("the event stream has not ended", collector.done.isCompleted)
            assertEquals(listOf("call", "mode:Merged", "mode:Idle", "ended"), order(collector.seen, call))
        }
        val late = collectToTheEnd(rig.accounts)
        assertTrue("a late collector waits for a stream that has ended", late.done.isCompleted)
        assertEquals(emptyList<AccountEvent>(), late.seen.toList())
    }

    @Test
    fun aRefusedBridgeStopLeavesTheEventStreamOpenAndCanBeTriedAgain() = runTest {
        val rig = rig(a)
        val events = collectToTheEnd(rig.accounts)
        rig.accounts.add(a)
        rig.bridge.refuseWith = PhoneError.WrongState
        repeat(2) {
            assertEquals(PhoneError.WrongState, assertThrows(PhoneException::class.java) { runBlocking { rig.accounts.stop() } }.error)
            assertTrue("the event stream ended with a Bridge that runs", events.done.isActive)
            assertEquals(PhoneError.Stopped, refused { rig.accounts.add(a) })
        }

        rig.bridge.refuseWith = null
        rig.accounts.stop()

        assertEquals(listOf("stop", "stop", "stop"), rig.bridge.commands.toList())
        assertEquals(emptyList<Account>(), rig.accounts.list.value)
        assertEquals(emptyList<Phone>(), rig.accounts.phones.value)
        assertTrue("the event stream has not ended", events.done.isCompleted)
        rig.accounts.stop() // a stop that succeeded is not done again
        assertEquals(3, rig.bridge.commands.size)
    }

    @Test
    fun aSecondStopJoinsTheFirstOneWhoseCallerWasCancelledAndWaitsForItsPhones() = runTest {
        val gate = kotlinx.coroutines.CompletableDeferred<Unit>()
        val rig = rig(a, b, gatedUser = a, gate = gate)
        rig.accounts.add(a)
        rig.accounts.add(b)
        val events = collectToTheEnd(rig.accounts)
        val first = launch { runCatching { rig.accounts.stop() } }
        testScheduler.runCurrent()
        first.cancel() // ends only its wait
        testScheduler.advanceUntilIdle()
        assertTrue(events.done.isActive)

        val again = launch { rig.accounts.stop() }
        testScheduler.runCurrent()
        assertTrue("the Bridge was stopped under a running phone", "stop" !in rig.bridge.commands)
        gate.complete(Unit)
        testScheduler.advanceUntilIdle()
        assertTrue(again.isCompleted && events.done.isCompleted)
        assertEquals(2, rig.bridge.stoppedPhonesWhenStopped)
    }

    @Test
    fun theEventsOfAPhoneThatAStopFoundBeingListedComeBeforeTheEndOfTheStream() = runTest {
        val rig = rig(a)
        val events = collectToTheEnd(rig.accounts)
        val scope = kotlinx.coroutines.CoroutineScope(Dispatchers.Unconfined)
        // App code that stops everything when it sees the account listed: on the thread of add, before the events go out.
        scope.launch { rig.accounts.list.first { a in it }; rig.accounts.stop() }
        rig.cores.getValue(a).send(CoreEvent.RegistrationChanged(Registration.Registered(60)))
        rig.accounts.add(a)
        scope.cancel()

        assertTrue(events.done.isCompleted)
        assertEquals(listOf(Registration.Registered(60)), events.seen.filterIsInstance<AccountEvent.RegistrationChanged>().map { it.registration })
        assertEquals(emptyList<Account>(), rig.accounts.list.value)
    }

    @Test
    fun aCollectorThatStopsAgainWhenTheStreamEndsDoesNotWaitForItself() = runTest {
        // Real threads: the test dispatcher would run the collector only once the stop is over.
        val rig = rig(a, phoneDispatcher = Dispatchers.Default)
        rig.accounts.add(a)
        val scope = kotlinx.coroutines.CoroutineScope(Dispatchers.Unconfined)
        val done = CountDownLatch(1)
        scope.launch {
            rig.accounts.events.collect { }
            runBlocking { rig.accounts.stop() }
            done.countDown()
        }
        kotlin.concurrent.thread(isDaemon = true) { runBlocking { rig.accounts.stop() } }
        assertTrue("the collector waits for the stop that waits for it", done.await(5, java.util.concurrent.TimeUnit.SECONDS))
        scope.cancel()
    }

    @Test
    fun aCollectorStartedInsideAnEventDoesNotGetThatEvent() = runTest {
        val rig = rig(a)
        val scope = kotlinx.coroutines.CoroutineScope(Dispatchers.Unconfined)
        val inner = java.util.concurrent.CopyOnWriteArrayList<AccountEvent>()
        var started = false
        scope.launch {
            rig.accounts.events.collect {
                if (!started) {
                    started = true
                    scope.launch { rig.accounts.events.collect { inner += it } }
                }
            }
        }
        rig.accounts.add(a)
        rig.cores.getValue(a).send(CoreEvent.RegistrationChanged(Registration.Registered(1)))
        rig.cores.getValue(a).send(CoreEvent.RegistrationChanged(Registration.Registered(2)))
        assertEquals(listOf(Registration.Registered(2)), inner.map { (it as AccountEvent.RegistrationChanged).registration })
        scope.cancel()
    }

    // R13

    @Test
    fun aCallThatEndsWithAModeGivesOneIdleModeEventBeforeItsEndedEventInEitherOrder() = runTest {
        for (mode in listOf(1, 2, 3)) {
            for (endFirst in listOf(true, false)) {
                val rig = rig(a)
                rig.accounts.add(a)
                val call = rig.active(a, 1)
                rig.bridge.emitMode(100L, mode)
                val events = collect(rig.accounts)
                if (endFirst) rig.ended(a, 1)
                rig.bridge.emitMode(100L, 0)
                if (!endFirst) rig.ended(a, 1)

                val name = "mode $mode, end first: $endFirst"
                assertEquals(name, listOf("mode:Idle", "ended"), order(events, call))
                assertEquals(name, 1, events.count { it is AccountEvent.ModeChanged })
            }
        }
    }

    @Test
    fun aCallThatEndsIdleGivesNoModeEvent() = runTest {
        val rig = rig(a)
        rig.accounts.add(a)
        val call = rig.active(a, 1)
        val events = collect(rig.accounts)
        rig.ended(a, 1)
        assertEquals(listOf("ended"), order(events, call))
    }

    @Test
    fun aCallEndedByRemovingItsAccountOrStoppingGivesItsIdleModeEventBeforeItsEndedEvent() = runTest {
        for (remove in listOf(true, false)) {
            val gate = kotlinx.coroutines.CompletableDeferred<Unit>()
            val rig = rig(a, gatedUser = a, gate = gate)
            rig.accounts.add(a)
            val call = rig.active(a, 1)
            rig.bridge.emitMode(100L, 2)
            val events = collect(rig.accounts)
            val ending = launch { if (remove) rig.accounts.remove(a) else rig.accounts.stop() }
            testScheduler.runCurrent()
            rig.ended(a, 1) // the phone ends its call while it stops
            gate.complete(Unit)
            ending.join()
            assertEquals(listOf("mode:Idle", "ended"), order(events, call))
        }
    }

    private class SwitchDriver : AudioDriver {
        @Volatile var running = false
        override fun start(microphone: Boolean): Boolean { running = true; return true }
        override fun stop() { running = false }
        override fun play(samples: ShortArray, sampleRate: Int) = Unit
    }

    @Test
    fun aMediaUpdateThatReadItsCountEarlierCannotOverwriteALaterOne() {
        val driver = SwitchDriver()
        val media = BridgeMedia(MediaOptions.Automatic, driver) { true }
        val active = AtomicInteger(1)
        val reading = CountDownLatch(1)
        val secondDone = CountDownLatch(1)
        val first = Thread {
            media.refresh {
                val count = active.get()
                reading.countDown()
                // The other thread's update runs now (or waits for this lock, which is what the fix does).
                secondDone.await(300, java.util.concurrent.TimeUnit.MILLISECONDS)
                count
            }
        }.also { it.start() }
        reading.await()
        active.set(0)
        media.refresh { 0 }
        secondDone.countDown()
        first.join()
        assertTrue("driver still running with no active call", !driver.running)
    }

    @Test
    fun twoThreadsUpdatingTheMediaCountEndWithTheDriverStoppedWhenNoCallIsActive() {
        class Driver : AudioDriver {
            @Volatile var running = false
            override fun start(microphone: Boolean): Boolean { running = true; return true }
            override fun stop() { running = false }
            override fun play(samples: ShortArray, sampleRate: Int) = Unit
        }
        repeat(200) {
            val driver = Driver()
            val media = BridgeMedia(MediaOptions.Automatic, driver) { true }
            val active = AtomicInteger()
            val go = CountDownLatch(1)
            val threads = List(2) { n ->
                Thread {
                    go.await()
                    repeat(500) {
                        // A call becomes active and ends again; the count is read where BridgeMedia says.
                        active.incrementAndGet()
                        media.refresh { active.get().also { Thread.yield() } }
                        active.decrementAndGet()
                        media.refresh { active.get().also { Thread.yield() } }
                    }
                }.also { it.name = "media-$n"; it.start() }
            }
            go.countDown()
            threads.forEach { it.join() }
            assertEquals(0, active.get())
            assertTrue("driver still running with no active call", !driver.running)
        }
    }
}

/**
 * R12 with real phones and a real Bridge: no Bridge command is given the key of a phone that is freed or being freed.
 * The probe sits above [NativeBridgeCore], so above the JNI library's own check of the handle: a failure here means that
 * the key was handed down, not that the Core used a freed phone.
 */
class RealAccountsTest {
    private fun account(user: TestServer.User) = Account(user.name, user.password, TestServer.host, TestServer.port)

    /** The real Bridge; [before] runs with each command's phones before [inner] gets it, and can keep the command from it. */
    private class WatchedBridge(
        private val inner: BridgeCore,
        private val before: (List<Long>) -> Boolean,
    ) : BridgeCore by inner {
        val commands = AtomicInteger()

        private fun run(phones: List<Long>, command: () -> Unit) {
            commands.incrementAndGet()
            if (before(phones)) command()
        }

        override fun focus(phone: Long, call: Long) = run(listOf(phone)) { inner.focus(phone, call) }
        override fun hold(phone: Long, call: Long) = run(listOf(phone)) { inner.hold(phone, call) }
        override fun split(phone: Long, call: Long) = run(listOf(phone)) { inner.split(phone, call) }
        override fun merge(phones: List<Long>, calls: List<Long>) = run(phones) { inner.merge(phones, calls) }
    }

    private fun within(body: suspend kotlinx.coroutines.CoroutineScope.() -> Unit) =
        runBlocking(Dispatchers.Default) { kotlinx.coroutines.withTimeout(60_000, body) }

    private suspend fun registered(phone: Phone) = phone.registration.first { it is Registration.Registered }

    @Test
    fun routingTheOldCallOfAPhoneTheAppStoppedIsStoppedWithNoNativeCall() = within {
        val bridge = WatchedBridge(NativeBridgeCore.start(48_000, 1_000)) { true }
        val accounts = Accounts(
            MediaOptions.Custom, null, bridge,
            { account, handle -> NativeCoreBridge.start(account, 48_000, bridge = handle) }, Dispatchers.Default,
        )
        val far = Phone.register(account(TestServer.b), MediaOptions.Synthetic)
        try {
            val phone = accounts.add(account(TestServer.a))
            registered(phone)
            val answering = launch(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) { far.incomingCalls.first().answer(false) }
            val call = accounts.dial(account(TestServer.a), TestServer.b.name, video = false)
            answering.join()
            accounts.focus(call)
            assertEquals(1, bridge.commands.get())

            phone.stop()

            for (command in listOf<() -> Unit>({ accounts.focus(call) }, { accounts.hold(call) }, { accounts.split(call) }, { accounts.merge(listOf(call, call)) })) {
                assertEquals(PhoneError.Stopped, assertThrows(PhoneException::class.java) { command() }.error)
            }
            assertEquals("native Bridge commands after the stop", 1, bridge.commands.get())
        } finally {
            far.stop()
            accounts.stop()
        }
    }

    @Test
    fun aStopThatMeetsABridgeCommandFreesThePhoneOnlyAfterTheCommand() = within {
        val inCommand = CountDownLatch(1)
        val freeing = CountDownLatch(1)
        val overlap = java.util.concurrent.atomic.AtomicBoolean()
        val bridge = WatchedBridge(NativeBridgeCore.start(48_000, 1_000)) {
            inCommand.countDown()
            // The stop gets half a second to start freeing the phone under this command; it must not.
            val freed = freeing.await(500, java.util.concurrent.TimeUnit.MILLISECONDS)
            if (freed) overlap.set(true)
            !freed
        }
        val accounts = Accounts(
            MediaOptions.Custom, null, bridge,
            { account, handle ->
                NativeCoreBridge.start(
                    account, 48_000, bridge = handle,
                    nativeStop = { freeing.countDown(); Native.phoneStop(it) },
                )
            },
            Dispatchers.Default,
        )
        val far = Phone.register(account(TestServer.b), MediaOptions.Synthetic)
        try {
            val phone = accounts.add(account(TestServer.a))
            registered(phone)
            val call = accounts.startCall(account(TestServer.a), TestServer.b.name, video = false)
            val command = launch(Dispatchers.IO) {
                try {
                    accounts.focus(call)
                } catch (_: PhoneException) {
                    // The call still rings: wrong_state is the Core's answer, given for a live phone.
                }
            }
            assertTrue(inCommand.await(10, java.util.concurrent.TimeUnit.SECONDS))
            phone.stop()
            command.join()

            assertTrue("the phone was being freed while a Bridge command had its pointer", !overlap.get())
            assertEquals(PhoneError.Stopped, assertThrows(PhoneException::class.java) { accounts.focus(call) }.error)
            assertEquals(1, bridge.commands.get())
        } finally {
            far.stop()
            accounts.stop()
        }
    }

    @Test
    fun commandsRacingTheStopsOfTheirPhonesNeverMeetAFreedPointer() = within {
        val freeing: MutableSet<Long> = java.util.concurrent.ConcurrentHashMap.newKeySet()
        val problems = java.util.concurrent.CopyOnWriteArrayList<String>()
        val bridge = WatchedBridge(NativeBridgeCore.start(48_000, 1_000)) { phones ->
            Thread.yield()
            val bad = phones.filter { it in freeing || it == 0L }
            if (bad.isNotEmpty()) problems += "a command got a freed phone"
            bad.isEmpty()
        }
        val accounts = Accounts(
            MediaOptions.Custom, null, bridge,
            { account, handle ->
                NativeCoreBridge.start(
                    account, 48_000, bridge = handle,
                    // The address is free again only once this returns; a later phone may then have it.
                    nativeStop = { phone -> freeing += phone; try { Native.phoneStop(phone) } finally { freeing -= phone } },
                )
            },
            Dispatchers.Default,
        )
        val users = listOf(account(TestServer.a), account(TestServer.b))
        try {
            repeat(10) { round ->
                val phones = users.map { accounts.add(it) }
                phones.forEach { registered(it) }
                val calls = listOf(accounts.startCall(users[0], "9999", video = false), accounts.startCall(users[1], "9999", video = false))
                val stopped = java.util.concurrent.atomic.AtomicBoolean()
                val threads = List(3) { n ->
                    kotlin.concurrent.thread {
                        var after = 0
                        while (after < 5) {
                            val afterStop = stopped.get()
                            if (afterStop) after++
                            try {
                                when (n) {
                                    0 -> accounts.merge(calls)
                                    1 -> accounts.merge(calls.reversed())
                                    else -> accounts.focus(calls[0])
                                }
                            } catch (e: PhoneException) {
                                if (afterStop && e.error != PhoneError.Stopped) problems += "round $round: ${e.error} after the stops"
                            } catch (e: Throwable) {
                                problems += "round $round: $e"
                            }
                        }
                    }
                }
                Thread.sleep((round % 4).toLong())
                val stops = phones.map { launch { it.stop() } }
                stops.forEach { it.join() }
                stopped.set(true)
                threads.forEach { it.join(10_000) }
                assertTrue("round $round: a command is stuck", threads.none { it.isAlive })
                assertEquals(emptyList<String>(), problems.toList())
                users.forEach { accounts.remove(it) }
            }
        } finally {
            accounts.stop()
        }
    }

    /** Runs [body] on a thread of its own, at most 10 s; a lock that blocks fails the test instead of freezing it. */
    private fun limited(what: String, body: () -> Unit): Throwable? {
        var thrown: Throwable? = null
        val thread = kotlin.concurrent.thread(isDaemon = true) {
            try {
                body()
            } catch (t: Throwable) {
                thrown = t
            }
        }
        thread.join(10_000)
        assertTrue("$what is stuck", !thread.isAlive)
        return thrown
    }

    /** A core that runs [beforeKey] on the routing thread before each key is taken. */
    private class SteppedCore(private val inner: CoreBridge, private val beforeKey: () -> Unit) : CoreBridge by inner {
        override fun withKey(command: (Long) -> Unit) {
            beforeKey()
            inner.withKey(command)
        }
    }

    /** Two accounts of one Accounts with a call between them, so that each has an active call. */
    private class Pair(val accounts: Accounts, val phones: List<Phone>, val calls: List<Call>, val bridge: WatchedBridge)

    private suspend fun pair(beforeKey: (Account) -> Unit = {}): Pair {
        val bridge = WatchedBridge(NativeBridgeCore.start(48_000, 1_000)) { true }
        val accounts = Accounts(
            MediaOptions.Custom, null, bridge,
            { account, handle -> SteppedCore(NativeCoreBridge.start(account, 48_000, bridge = handle)) { beforeKey(account) } },
            Dispatchers.Default,
        )
        try {
            val users = listOf(account(TestServer.a), account(TestServer.b))
            val phones = users.map { accounts.add(it) }
            phones.forEach { registered(it) }
            val dialled = accounts.startCall(users[0], users[1].user, video = false)
            val received = phones[1].incomingCall.first { it != null }!!
            received.answer(false)
            dialled.awaitConnected()
            received.awaitConnected()
            return Pair(accounts, phones, listOf(dialled, received), bridge)
        } catch (t: Throwable) {
            kotlinx.coroutines.withContext(kotlinx.coroutines.NonCancellable) { accounts.stop() }
            throw t
        }
    }

    /**
     * Runs [body], then stops [rig] within the same limit: a thread stuck in a command holds the Accounts lock, which
     * the stop needs too. When [body] failed, its failure is the one reported.
     */
    private suspend fun cleaningUp(rig: Pair, body: suspend () -> Unit) {
        val stop = { limited("the stop of the accounts") { runBlocking { rig.accounts.stop() } } }
        try {
            body()
        } catch (t: Throwable) {
            runCatching(stop)
            throw t
        }
        assertEquals(null, stop())
    }

    @Test
    fun aMergeThatNamesACallTwiceCountsItOnceAndDoesNotBlock() = within {
        val rig = pair()
        cleaningUp(rig) {
            val (a, b) = rig.calls
            val alone = limited("merge [a, a]") { rig.accounts.merge(listOf(a, a)) }
            assertEquals(PhoneError.NotMerged, (alone as PhoneException).error)

            assertEquals(null, limited("merge [a, b, a]") { rig.accounts.merge(listOf(a, b, a)) })
            a.mode.first { it == Accounts.Mode.Merged }
            b.mode.first { it == Accounts.Mode.Merged }
        }
    }

    @Test
    fun mergesOfTheSamePhonesInOppositeOrdersAtTheSameTimeDoNotBlockEachOtherOrTheStops() = within {
        val rig = pair()
        cleaningUp(rig) {
            val orders = listOf(rig.calls, rig.calls.reversed())
            val ready = java.util.concurrent.CyclicBarrier(2)
            val problems = java.util.concurrent.CopyOnWriteArrayList<String>()
            val merged = AtomicInteger()
            val stopping = java.util.concurrent.atomic.AtomicBoolean()
            val threads = orders.map { order ->
                kotlin.concurrent.thread(isDaemon = true) {
                    ready.await()
                    while (true) {
                        val last = stopping.get()
                        try {
                            rig.accounts.merge(order)
                            merged.incrementAndGet()
                        } catch (e: PhoneException) {
                            // A merge during the stops: the phone or its call is over. One that began before them must work.
                            if (!stopping.get()) problems += "${e.error}"
                            if (last) break
                        }
                    }
                }
            }
            awaitMerges(merged)
            stopping.set(true)
            assertEquals(null, limited("the stops") { runBlocking { rig.phones.map { launch { it.stop() } }.forEach { it.join() } } })
            threads.forEach { it.join(10_000) }
            assertTrue("a merge is stuck", threads.none { it.isAlive })
            assertEquals(emptyList<String>(), problems.toList())
        }
    }

    private fun awaitMerges(merged: AtomicInteger) {
        val until = System.nanoTime() + 10_000_000_000L
        while (merged.get() < 200) {
            assertTrue("only ${merged.get()} merges in 10 s", System.nanoTime() < until)
            Thread.sleep(1)
        }
    }

    @Test
    fun aStopThatWaitsForAPhoneInTheMiddleOfAMergeBlocksNeitherAndTheMergeIsStopped() = within {
        // Both lists: a stop of the first phone is queued for its key while the merge, which holds that key, goes on to
        // the next one; in [a, b, a] it takes the key with the stop queued a second time.
        for (repeated in listOf(false, true)) {
            var keys = -1
            val stops = java.util.concurrent.CopyOnWriteArrayList<kotlinx.coroutines.Job>()
            lateinit var rig: Pair
            val stopAt = if (repeated) 2 else 1
            rig = pair {
                if (keys >= 0 && keys++ == stopAt) {
                    val toStop = if (repeated) rig.phones.take(1) else rig.phones
                    toStop.forEach { phone -> stops += launch(Dispatchers.IO) { phone.stop() } }
                    Thread.sleep(300) // the stops reach the keys' locks
                }
            }
            cleaningUp(rig) {
                val (a, b) = rig.calls
                keys = 0
                val before = rig.bridge.commands.get()
                val thrown = limited("the merge") { rig.accounts.merge(if (repeated) listOf(a, b, a) else listOf(a, b)) }
                assertEquals(PhoneError.Stopped, (thrown as PhoneException).error)
                assertEquals(before, rig.bridge.commands.get())
                assertEquals(null, limited("the stop") { runBlocking { stops.forEach { it.join() } } })
                assertEquals(if (repeated) 1 else 2, stops.size)
            }
        }
    }

    /**
     * Two accounts of [accounts] each call a phone outside them with video; merged, so that neither call is held (a held
     * call sends no pictures). Returns once each far end has decoded five more pictures than when the merge was done;
     * [whileWaiting] runs again and again until then.
     */
    private suspend fun bothFarEndsDecodePictures(accounts: Accounts, whileWaiting: () -> Unit) {
        val users = TestServer.endpoint.users.map { account(it) }
        check(users.size == 4) { "this test needs four users, as scripts/with-testproxy.sh gives" }
        val far = users.drop(2).map { Phone.register(it, MediaOptions.Synthetic) }
        try {
            val phones = users.take(2).map { accounts.add(it) }
            phones.forEach { registered(it) }
            val received = ArrayList<Call>()
            val dialled = (0..1).map { i ->
                accounts.startCall(users[i], users[i + 2].user, video = true).also {
                    received += far[i].incomingCall.first { call -> call != null }!!
                    received[i].answer(true)
                    it.awaitConnected()
                    received[i].awaitConnected()
                }
            }
            dialled[1].mode.first { it == Accounts.Mode.Private }
            accounts.merge(dialled)
            for (call in dialled) {
                call.mode.first { it == Accounts.Mode.Merged }
                call.isOnHold.first { !it }
            }
            suspend fun decoded() = received.map { it.stats()?.videoFramesDecoded ?: 0L }
            val before = decoded()
            val until = System.nanoTime() + 20_000_000_000L
            while (true) {
                whileWaiting()
                val now = decoded()
                if (now.indices.all { now[it] >= before[it] + 5 }) return
                assertTrue("pictures decoded by the two far ends: $before at the merge, $now now", System.nanoTime() < until)
                kotlinx.coroutines.delay(50)
            }
        } finally {
            far.forEach { it.stop() }
        }
    }

    @Test
    fun theSyntheticPicturesOfEveryVideoCallReachItsFarEnd() = within {
        val accounts = Accounts(MediaOptions.Synthetic)
        try {
            bothFarEndsDecodePictures(accounts) {}
        } finally {
            accounts.stop()
        }
    }

    @Test
    fun thePicturesOfTheOneCameraReachTheFarEndOfTheCallsOfTwoAccounts() = within {
        var onPicture: PictureSink? = null
        val running = java.util.concurrent.atomic.AtomicBoolean()
        val starts = AtomicInteger()
        val driver = object : CameraDriver {
            override fun start(): Boolean {
                starts.incrementAndGet()
                running.set(true)
                return true
            }
            override fun stop() = running.set(false)
            override fun reclaim() = Unit
            override fun setFacing(facing: CameraFacing) = Unit
        }
        val accounts = Accounts(
            MediaOptions.Automatic, null, NativeBridgeCore.start(48_000, 1_000),
            { account, handle -> NativeCoreBridge.start(account, 48_000, bridge = handle) }, Dispatchers.Default,
            hasPermission = { true },
            camera = { sink -> driver.also { onPicture = sink } },
        )
        val luma = java.nio.ByteBuffer.allocateDirect(640 * 480)
        val chroma = List(2) { java.nio.ByteBuffer.allocateDirect(320 * 240) }
        try {
            bothFarEndsDecodePictures(accounts) {
                if (running.get()) onPicture?.invoke(PixelFormat.I420, 640, 480, 0, listOf(luma) + chroma, listOf(640, 320, 320))
            }
            assertEquals(1, starts.get())
        } finally {
            accounts.stop()
        }
        assertTrue("the camera still runs", !running.get())
    }

    @Test
    fun aModeCollectorThatWaitsForAPhonesStopDoesNotBlockIt() = within {
        val rig = pair()
        cleaningUp(rig) {
            rig.calls[1].mode.first { it != Accounts.Mode.Idle }
            val scope = kotlinx.coroutines.CoroutineScope(Dispatchers.Unconfined)
            val done = CountDownLatch(1)
            val once = java.util.concurrent.atomic.AtomicBoolean()
            scope.launch {
                rig.accounts.events.collect {
                    if (it is AccountEvent.ModeChanged && it.mode == Accounts.Mode.Merged && once.compareAndSet(false, true)) {
                        runBlocking { rig.phones[1].stop() }
                        done.countDown()
                    }
                }
            }
            rig.accounts.merge(rig.calls)
            assertTrue("the stop and the collector wait for each other", done.await(10, java.util.concurrent.TimeUnit.SECONDS))
            scope.cancel()
        }
    }

    @Test
    fun aBridgeStopThatMeetsAnAudioCallbackThatPushesAudioDoesNotBlock() {
        repeat(5) {
            val bridge = NativeBridgeCore.start(48_000, 0)
            val inCallback = CountDownLatch(1)
            val stopping = CountDownLatch(1)
            val pushed = java.util.concurrent.atomic.AtomicReference<Any?>()
            bridge.onAudio = { samples, rate ->
                if (inCallback.count > 0) {
                    inCallback.countDown()
                    stopping.await(5, java.util.concurrent.TimeUnit.SECONDS)
                    Thread.sleep(200) // the stop is inside the Core, waiting for this callback
                    pushed.set(try { bridge.pushAudio(samples, samples.size, rate, 1); "ok" } catch (e: PhoneException) { e.error })
                }
            }
            assertTrue(inCallback.await(5, java.util.concurrent.TimeUnit.SECONDS))
            assertEquals(null, limited("the stop of the Bridge") { stopping.countDown(); bridge.stop() })
            assertEquals(PhoneError.Stopped, pushed.get())
            assertEquals(PhoneError.Stopped, assertThrows(PhoneException::class.java) { bridge.focus(1L, 1L) }.error)
        }
    }

    @Test
    fun aBridgeThatRefusesToStopCanStillBeUsedAndStoppedLater() = within {
        val bridge = NativeBridgeCore.start(48_000, 0)
        val phone = NativeCoreBridge.start(account(TestServer.a), 48_000, bridge = bridge.handle)
        val refused = limited("the refused stop") { bridge.stop() }
        assertEquals(PhoneError.WrongState, (refused as PhoneException).error)
        assertTrue(bridge.handle != 0L)
        bridge.pushAudio(ShortArray(960), 960, 48_000, 1)
        phone.withKey { key ->
            assertEquals(PhoneError.NoSuchCall, assertThrows(PhoneException::class.java) { bridge.focus(key, 1L) }.error)
        }
        phone.stop()
        assertEquals(null, limited("the stop") { bridge.stop() })
        assertEquals(0L, bridge.handle)
        bridge.stop() // nothing left to do
    }

    @Test
    fun aPhoneStopThatMeetsStatsAndAnAudioCallbackThatPushesAudioDoesNotBlock() = within {
        val users = listOf(account(TestServer.a), account(TestServer.b))
        val core = NativeCoreBridge.start(users[0], 48_000)
        val far = Phone.register(users[1], MediaOptions.Synthetic)
        val phone = Phone(MediaOptions.Custom, null, core, Dispatchers.Default)
        val armed = java.util.concurrent.atomic.AtomicBoolean()
        val inCallback = CountDownLatch(1)
        val release = CountDownLatch(1)
        val callbackDone = CountDownLatch(1)
        phone.onAudio = { samples, rate ->
            if (armed.compareAndSet(true, false)) {
                inCallback.countDown()
                release.await(5, java.util.concurrent.TimeUnit.SECONDS)
                try { phone.pushAudio(samples, rate, 1) } catch (_: PhoneException) { }
                callbackDone.countDown()
            }
        }
        try {
            registered(phone)
            val answering = launch(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) { far.incomingCalls.first().answer(false) }
            val call = phone.dial(users[1].user, video = false)
            answering.join()
            armed.set(true)
            assertTrue(inCallback.await(5, java.util.concurrent.TimeUnit.SECONDS))
            val stats = kotlin.concurrent.thread(isDaemon = true) { runBlocking { call.stats() } }
            Thread.sleep(200)
            val stop = kotlin.concurrent.thread(isDaemon = true) { runBlocking { phone.stop() } }
            Thread.sleep(200) // the stop waits for the stats, which may wait for the callback
            assertTrue("the stats do not wait for the callback: this test shows nothing", stats.isAlive)
            release.countDown()
            // The Core gives the stats up after a while, which would also free a blocked callback: so it has to be quick.
            assertTrue("the callback waits for the stop", callbackDone.await(500, java.util.concurrent.TimeUnit.MILLISECONDS))
            listOf(stats, stop).forEach { it.join(10_000) }
            assertTrue("stats or the stop is stuck", !stats.isAlive && !stop.isAlive)
        } finally {
            assertEquals(null, limited("the far phone's stop") { runBlocking { far.stop() } })
        }
    }
}
