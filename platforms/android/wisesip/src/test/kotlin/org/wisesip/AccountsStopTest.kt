package org.wisesip

import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.CyclicBarrier
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import kotlin.concurrent.thread
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.async
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.wisesip.internal.BridgeCore
import org.wisesip.internal.CoreBridge
import org.wisesip.internal.Native
import org.wisesip.internal.NativeBridgeCore
import org.wisesip.internal.NativeCoreBridge

private const val LIMIT_MS = 20_000L

/** Runs [body] on real threads, with a time limit on its waits. */
private fun limited(body: suspend CoroutineScope.() -> Unit) = runBlocking(Dispatchers.Default) { withTimeout(LIMIT_MS, body) }

private suspend fun awaitTrue(what: String, condition: () -> Boolean) {
    val until = System.nanoTime() + 5_000_000_000L
    while (!condition()) {
        if (System.nanoTime() > until) throw AssertionError("timed out waiting for $what")
        delay(2)
    }
}

private fun errorOf(result: Result<*>): Any? = result.exceptionOrNull().let { (it as? PhoneException)?.error ?: it }

/** The stop against an add, and the callers of stop, remove, close and add that are cancelled. On fakes that behave as the Core. */
class AccountsStopTest {
    private val a = Account("2001", "pw", "test")
    private val b = Account("2003", "pw", "test")

    /** As the real phone: a stop that was asked for goes on whoever waits for it, and ends when [gate] opens. */
    private class SlowCore(val inner: FakeCore, val gate: CompletableDeferred<Unit>, var failures: Int) : CoreBridge by inner {
        private val asked = AtomicBoolean()
        private val done = CompletableDeferred<Unit>()
        val isStopped get() = done.isCompleted
        val isAsked get() = asked.get()

        /** What a failing [stop] throws, once [failGate] opens. */
        var failWith = PhoneError.Busy
        var failGate: CompletableDeferred<Unit>? = null

        override fun requestStop() {
            if (asked.compareAndSet(false, true)) {
                CoroutineScope(Dispatchers.IO).launch {
                    gate.await()
                    inner.stop()
                    done.complete(Unit)
                }
            }
        }

        override suspend fun stop() {
            requestStop()
            if (failures > 0) {
                failures--
                failGate?.await()
                throw PhoneException(failWith)
            }
            done.await()
        }
    }

    /** As the real Bridge: refuses to stop while a phone that was started on it is not stopped. */
    private class StrictBridge(val inner: FakeBridgeCore, val phones: () -> List<SlowCore>) : BridgeCore by inner {
        val stops = CopyOnWriteArrayList<String>()

        override fun stop() {
            if (phones().any { !it.isStopped }) {
                stops += "refused"
                throw PhoneException(PhoneError.WrongState)
            }
            stops += "stopped"
        }
    }

    private class Rig(
        media: MediaOptions = MediaOptions.Custom,
        dispatcher: CoroutineDispatcher = Dispatchers.Default,
        val starting: (Account) -> Unit = {},
        val made: (SlowCore) -> Unit = {},
        audio: org.wisesip.media.AudioDriver? = null,
    ) {
        val cores = ConcurrentHashMap<Account, SlowCore>()
        val started = CopyOnWriteArrayList<SlowCore>()
        val gates = ConcurrentHashMap<Account, CompletableDeferred<Unit>>()
        val fake = FakeBridgeCore()
        val bridge = StrictBridge(fake) { started }
        val accounts = Accounts(media, null, bridge, { account, _ ->
            starting(account)
            val core = FakeCore().also { it.phoneKey = 100L + started.size }
            SlowCore(core, gateOf(account), 0).also { made(it); started += it; cores[account] = it }
        }, dispatcher, audio = { audio })
        val ended = CountDownLatch(1)

        init {
            CoroutineScope(Dispatchers.Unconfined).launch {
                accounts.events.collect { }
                ended.countDown()
            }
        }

        fun gateOf(account: Account) = gates.computeIfAbsent(account) { CompletableDeferred() }
        fun open(vararg users: Account) = users.forEach { gateOf(it).complete(Unit) }

        fun assertStoppedOnce() {
            assertEquals(listOf("stopped"), bridge.stops.toList())
            assertEquals(emptyList<Account>(), accounts.list.value)
            assertTrue("the event stream has not ended", ended.await(5, TimeUnit.SECONDS))
        }
    }

    // A stop against an add

    @Test
    fun aStopWaitsForAPhoneThatIsStartingAndForTheStopOfThatRejectedPhone() = limited {
        val inStart = CountDownLatch(1)
        val go = CountDownLatch(1)
        val rig = Rig(starting = { inStart.countDown(); go.await(10, TimeUnit.SECONDS) })
        val adding = async(Dispatchers.IO) { runCatching { rig.accounts.add(a) } }
        assertTrue(inStart.await(5, TimeUnit.SECONDS))
        val stopping = async { runCatching { rig.accounts.stop() } }
        delay(100)
        assertEquals("the Bridge was stopped while a phone was starting on it", emptyList<String>(), rig.bridge.stops.toList())

        go.countDown()
        assertEquals(PhoneError.Stopped, errorOf(adding.await()))
        delay(100)
        assertEquals("the Bridge was stopped while the rejected phone ran", emptyList<String>(), rig.bridge.stops.toList())
        assertTrue(stopping.isActive)

        rig.open(a)
        assertEquals(null, errorOf(stopping.await()))
        rig.assertStoppedOnce()
    }

    @Test
    fun aPhoneThatCouldNotStartDoesNotKeepAStopWaitingAndItsErrorIsTheAddsOwn() = limited {
        val inStart = CountDownLatch(1)
        val go = CountDownLatch(1)
        val rig = Rig(starting = {
            inStart.countDown()
            go.await(10, TimeUnit.SECONDS)
            throw PhoneException(PhoneError.Unsupported)
        })
        val adding = async(Dispatchers.IO) { runCatching { rig.accounts.add(a) } }
        assertTrue(inStart.await(5, TimeUnit.SECONDS))
        val stopping = async { runCatching { rig.accounts.stop() } }
        delay(100)
        assertTrue("the stop did not wait for the add", stopping.isActive)
        go.countDown()
        assertEquals(PhoneError.Unsupported, errorOf(adding.await()))
        assertEquals(null, errorOf(stopping.await()))
        rig.assertStoppedOnce()
    }

    @Test
    fun aStopWaitsForAPhoneThatWasRejectedForItsInputs() = limited {
        val rig = Rig(MediaOptions.Synthetic, made = { it.inner.refuseWith = PhoneError.Unsupported })
        assertEquals(PhoneError.Unsupported, errorOf(runCatching { rig.accounts.add(a) }))
        val stopping = async { runCatching { rig.accounts.stop() } }
        delay(100)
        assertEquals(emptyList<String>(), rig.bridge.stops.toList())
        rig.open(a)
        assertEquals(null, errorOf(stopping.await()))
        rig.assertStoppedOnce()
    }

    @Test
    fun aRejectedPhoneWhoseStopFailsIsReportedByTheStopAndTriedAgain() = limited {
        val inStart = CountDownLatch(1)
        val go = CountDownLatch(1)
        val rig = Rig(starting = { inStart.countDown(); go.await(10, TimeUnit.SECONDS) }, made = { it.failures = 1 })
        val adding = async(Dispatchers.IO) { runCatching { rig.accounts.add(a) } }
        assertTrue(inStart.await(5, TimeUnit.SECONDS))
        val first = async { runCatching { rig.accounts.stop() } }
        delay(50)
        go.countDown()
        assertEquals(PhoneError.Stopped, errorOf(adding.await()))
        assertTrue("the first stop reports no failure", errorOf(first.await()) in listOf(PhoneError.Busy, PhoneError.WrongState))

        val again = async { runCatching { rig.accounts.stop() } }
        delay(100)
        assertTrue("the second stop did not wait for the phone", again.isActive)
        rig.open(a)
        assertEquals(null, errorOf(again.await()))
        assertEquals("stopped", rig.bridge.stops.last())
        assertEquals(1, rig.bridge.stops.count { it == "stopped" })
    }

    @Test
    fun aPhoneIsStartedOnlyInsideTheBridgesLeaseWithThePointerItGives() = limited {
        var refuse = false
        val inLease = AtomicBoolean()
        val starts = CopyOnWriteArrayList<Pair<Long, Boolean>>()
        val bridge = object : BridgeCore by FakeBridgeCore() {
            override val handle: Long get() = 0L // what it reads as while the Bridge stops
            override fun <T> withHandle(command: (Long) -> T): T {
                if (refuse) throw PhoneException(PhoneError.Stopped)
                inLease.set(true)
                return try { command(55L) } finally { inLease.set(false) }
            }
        }
        val accounts = Accounts(
            MediaOptions.Custom, null, bridge,
            { _, handle -> starts += handle to inLease.get(); FakeCore().also { it.phoneKey = 100L } }, Dispatchers.Default,
        )
        accounts.add(a)
        refuse = true
        assertEquals(PhoneError.Stopped, errorOf(runCatching { accounts.add(b) }))
        assertEquals(listOf(55L to true), starts.toList())
        accounts.stop()
    }

    @Test
    fun aRejectedPhoneThatHadTheKeyOfAPhoneTheAppStoppedFreesItForTheNextPhone() = limited {
        val c = Account("2004", "pw", "test")
        lateinit var rig: Rig
        rig = Rig(
            MediaOptions.Synthetic,
            starting = { if (it == c) rig.fake.emitMode(100L, 3) }, // c's first mode, before it is listed
            made = {
                it.inner.phoneKey = 100L
                if (rig.started.size == 1) it.inner.refuseWith = PhoneError.Unsupported
            },
        )
        rig.open(a, b, c)
        val stopped = rig.accounts.add(a)
        stopped.stop()
        assertEquals(PhoneError.Unsupported, errorOf(runCatching { rig.accounts.add(b) }))
        rig.accounts.remove(b) // waits for the rejected phone

        val phone = rig.accounts.add(c)
        rig.cores.getValue(c).inner.send(snapshot(id = 1, state = CallState.Active, answered = true))
        awaitTrue("the mode that came before the phone was listed") { phone.calls.value.singleOrNull()?.mode?.value == Accounts.Mode.Merged }
        rig.accounts.stop()
    }

    @Test
    fun aRejectedPhoneIsWaitedForBeforeItsAddIsOver() = limited {
        // Unconfined: the stop goes on inside the call that ends the add, so it sees exactly what was done before that.
        val inStart = CountDownLatch(1)
        val go = CountDownLatch(1)
        val rig = Rig(dispatcher = Dispatchers.Unconfined, starting = { inStart.countDown(); go.await(10, TimeUnit.SECONDS) })
        val adding = async(Dispatchers.IO) { runCatching { rig.accounts.add(a) } }
        assertTrue(inStart.await(5, TimeUnit.SECONDS))
        rig.accounts.close()
        go.countDown()
        assertEquals(PhoneError.Stopped, errorOf(adding.await()))
        assertEquals("the stop went on without the rejected phone", emptyList<String>(), rig.bridge.stops.toList())
        rig.open(a)
        assertEquals(null, errorOf(runCatching { rig.accounts.stop() }))
        rig.assertStoppedOnce()
    }

    @Test
    fun theFailedStopOfAPhoneRejectedDuringAStopIsThatStopsResult() = limited {
        val inStart = CountDownLatch(1)
        val go = CountDownLatch(1)
        // Unconfined: b's stop has failed before its add is over, so before the stop of the accounts looks at it.
        val rig = Rig(
            dispatcher = Dispatchers.Unconfined,
            starting = { if (it == b) { inStart.countDown(); go.await(10, TimeUnit.SECONDS) } },
            made = { it.failures = 1 },
        )
        rig.accounts.add(a)
        rig.cores.getValue(a).failures = 0
        val adding = async(Dispatchers.IO) { runCatching { rig.accounts.add(b) } }
        assertTrue(inStart.await(5, TimeUnit.SECONDS))
        val stopping = async { runCatching { rig.accounts.stop() } }
        delay(50)
        go.countDown()
        assertEquals(PhoneError.Stopped, errorOf(adding.await()))
        awaitTrue("the failed stop of b's phone") { rig.cores.getValue(b).failures == 0 }
        delay(50)
        rig.open(a, b)
        assertEquals(PhoneError.Busy, errorOf(stopping.await()))
    }

    @Test
    fun theFailedStopOfAPhoneRejectedWhileTheDevicesCloseIsThatStopsResultToo() = limited {
        val inStart = CountDownLatch(1)
        val go = CountDownLatch(1)
        val opened = CountDownLatch(1)
        val closing = CountDownLatch(1)
        val audio = object : org.wisesip.media.AudioDriver {
            override fun start(microphone: Boolean): Boolean {
                opened.countDown()
                return true
            }
            override fun stop() {
                closing.await(800, TimeUnit.MILLISECONDS)
            }
            override fun play(samples: ShortArray, sampleRate: Int) = Unit
        }
        val rig = Rig(
            MediaOptions.Automatic,
            starting = { if (it == b) { inStart.countDown(); go.await(10, TimeUnit.SECONDS) } },
            made = { it.failures = 1 },
            audio = audio,
        )
        rig.accounts.add(a)
        rig.cores.getValue(a).failures = 0
        rig.cores.getValue(a).inner.send(snapshot(id = 1, state = CallState.Active, answered = true))
        assertTrue(opened.await(5, TimeUnit.SECONDS))
        val adding = async(Dispatchers.IO) { runCatching { rig.accounts.add(b) } }
        assertTrue(inStart.await(5, TimeUnit.SECONDS))
        rig.accounts.close()
        rig.open(a)
        go.countDown()
        assertEquals(PhoneError.Stopped, errorOf(adding.await()))
        awaitTrue("its failed stop") { rig.cores.getValue(b).failures == 0 }
        delay(50)
        closing.countDown() // only now do the devices close
        rig.open(b)
        assertEquals(PhoneError.Busy, errorOf(runCatching { rig.accounts.stop() }))
    }

    @Test
    fun aRemovalThatFailsWhileTheDevicesCloseIsTheStopsResult() = limited {
        val opened = CountDownLatch(1)
        val closing = CountDownLatch(1)
        val audio = object : org.wisesip.media.AudioDriver {
            override fun start(microphone: Boolean): Boolean {
                opened.countDown()
                return true
            }
            override fun stop() {
                closing.await(800, TimeUnit.MILLISECONDS)
            }
            override fun play(samples: ShortArray, sampleRate: Int) = Unit
        }
        val fail = CompletableDeferred<Unit>()
        val rig = Rig(MediaOptions.Automatic, audio = audio)
        rig.accounts.add(a)
        rig.accounts.add(b)
        rig.cores.getValue(b).failures = 1
        rig.cores.getValue(b).failGate = fail
        rig.cores.getValue(a).inner.send(snapshot(id = 1, state = CallState.Active, answered = true))
        assertTrue(opened.await(5, TimeUnit.SECONDS))
        val removal = async { runCatching { rig.accounts.remove(b) } }
        awaitTrue("the removal") { rig.cores.getValue(b).isAsked }
        rig.accounts.close()
        rig.open(a, b)
        fail.complete(Unit)
        assertEquals(PhoneError.Busy, errorOf(removal.await()))
        closing.countDown()
        assertEquals(PhoneError.Busy, errorOf(runCatching { rig.accounts.stop() }))
    }

    // Several phones

    @Test
    fun aPhoneThatIsStuckInItsStopDoesNotKeepTheOthersRunning() = limited {
        for (close in listOf(false, true)) {
            val rig = Rig()
            rig.accounts.add(a)
            rig.accounts.add(b)
            rig.open(b) // a's stop does not end
            if (close) rig.accounts.close()
            val stopping = async { runCatching { rig.accounts.stop() } }
            awaitTrue("the stop of the other phone (close: $close)") { rig.cores.getValue(b).isStopped }
            assertTrue(stopping.isActive)
            assertEquals(emptyList<String>(), rig.bridge.stops.toList())
            rig.open(a)
            assertEquals(null, errorOf(stopping.await()))
            rig.assertStoppedOnce()
        }
    }

    @Test
    fun everyPhoneIsAskedToStopAlsoWhileACollectorOfTheEmptyListBlocks() = limited {
        val rig = Rig()
        rig.accounts.add(a)
        rig.accounts.add(b)
        rig.open(a, b)
        val asked = CompletableDeferred<Boolean>()
        CoroutineScope(Dispatchers.Unconfined).launch {
            rig.accounts.list.collect { accounts ->
                if (accounts.isEmpty()) {
                    val until = System.nanoTime() + 2_000_000_000L
                    while (System.nanoTime() < until && !rig.started.all { it.isAsked }) Thread.sleep(5)
                    asked.complete(rig.started.all { it.isAsked })
                }
            }
        }
        rig.accounts.stop()
        assertTrue("the phones were asked only after the collector returned", asked.await())
        rig.assertStoppedOnce()
    }

    @Test
    fun theFailureReportedIsTheFirstInTheOrderOfTheAccountsNotTheFirstToHappen() = limited {
        val late = CompletableDeferred<Unit>()
        val rig = Rig(made = { it.failures = 1 })
        rig.accounts.add(a)
        rig.accounts.add(b)
        rig.cores.getValue(a).failGate = late
        rig.cores.getValue(b).failWith = PhoneError.Unsupported
        val stopping = async { runCatching { rig.accounts.stop() } }
        awaitTrue("the failure of b's phone") { rig.cores.getValue(b).failures == 0 }
        delay(50)
        late.complete(Unit)
        assertEquals(PhoneError.Busy, errorOf(stopping.await()))
    }

    @Test
    fun aStopAfterOneInWhichAListedPhoneFailedTriesThatPhoneAgain() = limited {
        val rig = Rig()
        rig.accounts.add(a)
        rig.accounts.add(b)
        rig.cores.getValue(a).failures = 1
        rig.open(b)
        assertEquals(PhoneError.Busy, errorOf(runCatching { rig.accounts.stop() }))
        assertEquals(listOf("refused"), rig.bridge.stops.toList())
        assertEquals(emptyList<Account>(), rig.accounts.list.value)
        assertEquals("the event stream ended with a Bridge that runs", 1L, rig.ended.count)

        val again = async { runCatching { rig.accounts.stop() } }
        delay(100)
        assertTrue("the second stop did not wait for the phone", again.isActive)
        rig.open(a)
        assertEquals(null, errorOf(again.await()))
        assertEquals(listOf("refused", "stopped"), rig.bridge.stops.toList())
        assertTrue(rig.ended.await(5, TimeUnit.SECONDS))
    }

    // Cancelled callers

    @Test
    fun aCancelledStopGoesOnForTheOtherCallersForCloseAndForItself() = limited {
        val rig = Rig()
        rig.accounts.add(a)
        val ui = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val first = ui.launch { rig.accounts.stop() }
        awaitTrue("the stop to begin") { rig.accounts.list.value.isEmpty() }
        rig.accounts.close()
        val others = List(3) { async { runCatching { rig.accounts.stop() } } }
        delay(50)
        first.cancel()
        first.join() // the cancelled caller does not wait any more
        delay(100)
        assertTrue("another caller got a result from the cancellation", others.all { it.isActive })
        assertEquals(emptyList<String>(), rig.bridge.stops.toList())

        rig.open(a)
        others.forEach { assertEquals(null, errorOf(it.await())) }
        rig.assertStoppedOnce()
        assertEquals(null, errorOf(runCatching { rig.accounts.stop() }))
        rig.assertStoppedOnce()
    }

    @Test
    fun aStopWhoseOnlyCallerIsCancelledStillStopsEverything() = limited {
        val rig = Rig()
        rig.accounts.add(a)
        rig.accounts.add(b)
        val first = CoroutineScope(Dispatchers.Default).launch { rig.accounts.stop() }
        awaitTrue("the stop to begin") { rig.accounts.list.value.isEmpty() }
        first.cancel()
        first.join()
        rig.open(a, b)
        awaitTrue("the Bridge's stop") { rig.bridge.stops.isNotEmpty() }
        rig.assertStoppedOnce()
        assertEquals(null, errorOf(runCatching { rig.accounts.stop() }))
    }

    @Test
    fun aStopCalledByACoroutineThatIsCancelledAlreadyStillStops() = limited {
        val rig = Rig()
        rig.accounts.add(a)
        rig.open(a)
        val job = launch { try { awaitCancelled() } finally { runCatching { rig.accounts.stop() } } }
        delay(20)
        job.cancel()
        job.join()
        assertEquals(null, errorOf(runCatching { rig.accounts.stop() }))
        rig.assertStoppedOnce()
    }

    private suspend fun awaitCancelled(): Nothing = kotlinx.coroutines.awaitCancellation()

    @Test
    fun closeStopsEverythingAndAStopAfterItGivesItsResult() = limited {
        val rig = Rig()
        rig.accounts.add(a)
        rig.accounts.close()
        assertEquals("close has begun the stop when it returns", PhoneError.Stopped, errorOf(runCatching { rig.accounts.add(b) }))
        rig.accounts.close()
        val stopping = async { runCatching { rig.accounts.stop() } }
        delay(50)
        assertTrue(stopping.isActive)
        rig.open(a)
        assertEquals(null, errorOf(stopping.await()))
        rig.assertStoppedOnce()
    }

    @Test
    fun aCancelledRemovalGoesOnAndAStopAndOtherRemovalsWaitForItsPhone() = limited {
        val rig = Rig()
        rig.accounts.add(a)
        rig.accounts.add(b)
        val first = CoroutineScope(Dispatchers.Default).launch { rig.accounts.remove(a) }
        awaitTrue("the removal to begin") { rig.accounts.list.value == listOf(b) }
        val second = async { runCatching { rig.accounts.remove(a.copy(password = "other")) } }
        delay(50)
        assertTrue("a second removal returned before the phone had stopped", second.isActive)
        first.cancel()
        first.join()
        rig.open(b)
        val stopping = async { runCatching { rig.accounts.stop() } }
        delay(100)
        assertTrue("a caller got a result from the cancellation", second.isActive && stopping.isActive)
        assertEquals(emptyList<String>(), rig.bridge.stops.toList())

        rig.open(a)
        assertEquals(null, errorOf(second.await()))
        assertEquals(null, errorOf(stopping.await()))
        rig.assertStoppedOnce()
    }

    @Test
    fun theKeyOfARemovedPhoneIsFreeOnlyOnceThePhoneHasStopped() = limited {
        // Every phone gets the same key, as when the Core gives a freed address again.
        val rig = Rig(made = { it.inner.phoneKey = 100L })
        rig.accounts.add(a)
        val first = CoroutineScope(Dispatchers.Default).launch { rig.accounts.remove(a) }
        awaitTrue("the removal to begin") { rig.accounts.list.value.isEmpty() }
        first.cancel()
        first.join()
        rig.fake.emitMode(100L, 3) // the phone still stops: its mode is kept for nobody
        rig.open(a, b)
        awaitTrue("the phone's stop") { rig.cores.getValue(a).isStopped }

        val phone = rig.accounts.add(b)
        rig.cores.getValue(b).inner.send(snapshot(id = 1, state = CallState.Active, answered = true))
        awaitTrue("the call") { phone.calls.value.size == 1 }
        delay(50)
        assertEquals(Accounts.Mode.Idle, phone.calls.value.single().mode.value)
        rig.fake.emitMode(100L, 2)
        awaitTrue("the new phone's own mode") { phone.calls.value.single().mode.value == Accounts.Mode.Private }
        rig.accounts.stop()
    }

    @Test
    fun aRemovalThatFailedCanBeTriedAgain() = limited {
        val rig = Rig(made = { it.failures = 1 })
        rig.accounts.add(a)
        assertEquals(PhoneError.Busy, errorOf(runCatching { rig.accounts.remove(a) }))
        val again = async { runCatching { rig.accounts.remove(a) } }
        delay(100)
        assertTrue("the second removal did not wait for the phone", again.isActive)
        rig.open(a)
        assertEquals(null, errorOf(again.await()))
        rig.accounts.stop()
        rig.assertStoppedOnce()
    }

    @Test
    fun addsWhoseCallersAreCancelledAreListedOrRejectedAndAStopWaitsForAll() = limited {
        val inStart = CountDownLatch(2)
        val go = CountDownLatch(1)
        val rig = Rig(starting = { inStart.countDown(); go.await(10, TimeUnit.SECONDS) })
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        val results = CopyOnWriteArrayList<Any?>()
        val adds = listOf(a, b).map { user -> scope.launch { results += errorOf(runCatching { rig.accounts.add(user) }) } }
        assertTrue(inStart.await(5, TimeUnit.SECONDS))
        assertEquals(PhoneError.InvalidArgument, errorOf(runCatching { rig.accounts.add(a) }))
        adds[0].cancel()
        val cancelled = scope.launch(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) { rig.accounts.stop() } // has begun now
        assertEquals(PhoneError.Stopped, errorOf(runCatching { rig.accounts.add(Account("2004", "pw", "test")) }))
        cancelled.cancel()
        val stopping = async { runCatching { rig.accounts.stop() } }
        go.countDown()
        adds.forEach { it.join() }
        assertEquals(listOf(PhoneError.Stopped, PhoneError.Stopped), results.toList())
        delay(50)
        assertTrue(stopping.isActive)
        rig.open(a, b)
        assertEquals(null, errorOf(stopping.await()))
        rig.assertStoppedOnce()
    }

    /** The scope has no parent and nobody cancels it. What could go is its dispatcher, which only a test can choose. */
    @Test
    fun callersGetAFailureAndNeitherWaitForEverNorSeeACancellationWhenTheSdksDispatcherTakesNoWork() = limited {
        val executor = Executors.newSingleThreadExecutor()
        val rig = Rig(dispatcher = executor.asCoroutineDispatcher())
        rig.accounts.add(a)
        rig.accounts.add(b)
        executor.shutdown()
        rig.accounts.close()
        for (call in listOf<suspend () -> Unit>({ rig.accounts.remove(a) }, { rig.accounts.stop() }, { rig.accounts.stop() })) {
            val failure = runCatching { withTimeout(5_000) { call() } }.exceptionOrNull()
            assertTrue("got $failure", failure is IllegalStateException && failure !is CancellationException)
        }
        assertEquals(PhoneError.Stopped, errorOf(runCatching { rig.accounts.add(a) }))
    }

    @Test
    fun everyCallerGetsTheFailureWhenTheSdksDispatcherThrows() = limited {
        val dispatcher = EndingDispatcher()
        val rig = Rig(dispatcher = dispatcher)
        rig.accounts.add(a)
        rig.accounts.add(b)
        dispatcher.ended = true
        for (call in listOf<suspend () -> Unit>({ rig.accounts.remove(a) }, { rig.accounts.stop() }, { rig.accounts.stop() })) {
            val failure = runCatching { withTimeout(3_000) { call() } }.exceptionOrNull()
            assertTrue("got $failure", failure is IllegalStateException && failure !is CancellationException)
        }
        rig.accounts.close() // has nobody to tell
    }

}

/** As Dispatchers.Default after the public Dispatchers.shutdown(), which would end it for the whole test JVM: its dispatch throws. */
private class EndingDispatcher : CoroutineDispatcher() {
    @Volatile
    var ended = false

    override fun dispatch(context: kotlin.coroutines.CoroutineContext, block: Runnable) {
        if (ended) throw java.util.concurrent.RejectedExecutionException("the dispatcher was terminated")
        Dispatchers.Default.dispatch(context, block)
    }
}

/** The stop against an add, with a real Bridge and real phones. */
class RealAccountsStopTest {
    @Test
    fun aNativeStopThatIsRefusedIsTheResultOfThePhonesStopAndTheEventsStillEnd() = limited {
        val handles = CopyOnWriteArrayList<Long>()
        val core = NativeCoreBridge.start(user, 48_000, nativeStop = { handles += it; 8 })
        try {
            repeat(2) { assertEquals(PhoneError.InCallback, errorOf(runCatching { core.stop() })) }
            core.events.collect { } // finishes
            assertEquals(PhoneError.Stopped, errorOf(runCatching { core.setMuted(true) }))
        } finally {
            assertEquals(1, handles.size)
            handles.forEach { Native.phoneStop(it) } // the seam did not stop the phone
        }
    }

    private val user = Account(TestServer.a.name, TestServer.a.password, TestServer.host, TestServer.port)

    @Test
    fun aStopDoesNotFreeTheBridgeWhileAPhoneIsStartingOnIt() = limited {
        val inStart = CountDownLatch(1)
        val go = CountDownLatch(1)
        val freed = AtomicBoolean()
        val bridge = NativeBridgeCore.start(48_000, 1_000)
        val watched = object : BridgeCore by bridge {
            override fun stop() {
                bridge.stop()
                freed.set(true)
            }
        }
        val accounts = Accounts(MediaOptions.Custom, null, watched, { account, handle ->
            NativeCoreBridge.start(account, 48_000, bridge = handle, abiVersion = {
                inStart.countDown()
                go.await(10, TimeUnit.SECONDS)
                // After the Bridge is freed its pointer must not reach the library: the start is refused instead.
                if (freed.get()) 0 else Native.abiVersion()
            })
        }, Dispatchers.Default)
        val adding = async(Dispatchers.IO) { runCatching { accounts.add(user) } }
        assertTrue(inStart.await(5, TimeUnit.SECONDS))
        val stopping = async { runCatching { accounts.stop() } }
        delay(300)
        val freedEarly = freed.get()
        go.countDown()
        val added = adding.await()
        val stopped = stopping.await()

        assertTrue("the Bridge was freed while a phone was starting on it", !freedEarly)
        assertEquals(PhoneError.Stopped, errorOf(added))
        assertEquals(null, errorOf(stopped))
        assertTrue(freed.get())
    }

    /** Through the public API only. `WISESIP_STRESS_ROUNDS` sets the rounds (300 without it). */
    @Test
    fun anAddRacingAStopIsAddedOrStoppedAndTheStopAlwaysSucceeds() {
        val rounds = System.getenv("WISESIP_STRESS_ROUNDS")?.toInt() ?: 300
        val random = java.util.Random(7)
        val adds = ConcurrentHashMap<String, AtomicInteger>()
        val stops = ConcurrentHashMap<String, AtomicInteger>()
        fun count(map: ConcurrentHashMap<String, AtomicInteger>, result: Result<*>) {
            map.computeIfAbsent((errorOf(result) ?: "ok").toString()) { AtomicInteger() }.incrementAndGet()
        }
        repeat(rounds) { round ->
            val accounts = Accounts(MediaOptions.Custom)
            val spin = random.nextInt(1500) * 1000L
            val ready = CyclicBarrier(2)
            val adding = thread(isDaemon = true) {
                ready.await()
                count(adds, runCatching { accounts.add(user) })
            }
            ready.await()
            val until = System.nanoTime() + spin
            while (System.nanoTime() < until) Thread.onSpinWait()
            val stopped = runCatching { runBlocking { withTimeout(LIMIT_MS) { accounts.stop() } } }
            count(stops, stopped)
            adding.join(LIMIT_MS)
            assertTrue("round $round: add is stuck", !adding.isAlive)
            // A refused Bridge is stopped once its phone is gone, so that a failed round leaves nothing behind.
            var tries = 0
            while (stopped.isFailure && tries++ < 100 && runCatching { runBlocking { accounts.stop() } }.isFailure) Thread.sleep(20)
        }
        println("STRESS rounds=$rounds add=$adds stop=$stops")
        assertEquals("what stop gave", setOf("ok"), stops.keys.toSet())
        assertTrue("what add gave: $adds", (adds.keys - setOf("ok", "Stopped")).isEmpty())
    }

    @Test
    fun aPhonesKeyIsRefusedFromTheMomentAStopIsAskedForAlsoBeforeItRuns() = limited {
        val queued = CopyOnWriteArrayList<Runnable>()
        val later = object : CoroutineDispatcher() {
            override fun dispatch(context: kotlin.coroutines.CoroutineContext, block: Runnable) {
                queued += block
            }
        }
        val core = NativeCoreBridge.start(user, 48_000, stopOn = later)
        val ran = AtomicInteger()
        core.withKey { ran.incrementAndGet() }
        core.requestStop()
        val refused = runCatching { core.withKey { ran.incrementAndGet() } }
        assertTrue("the stop has not run", queued.size == 1 && core.phoneKey != 0L)
        queued.forEach { it.run() }
        core.stop()
        assertEquals(PhoneError.Stopped, errorOf(refused))
        assertEquals(1, ran.get())
    }

    @Test
    fun aBridgeIsNotFreedUnderItsPointerAndGivesNoneOnceItsStopHasBegun() = limited {
        val bridge = NativeBridgeCore.start(48_000, 0)
        val inside = CountDownLatch(1)
        val go = CountDownLatch(1)
        val pointers = CopyOnWriteArrayList<Long>()
        val using = async(Dispatchers.IO) { bridge.withHandle { pointers += it; inside.countDown(); go.await(10, TimeUnit.SECONDS) } }
        assertTrue(inside.await(5, TimeUnit.SECONDS))
        val stopping = async(Dispatchers.IO) { bridge.stop() }
        awaitTrue("the stop to begin") { bridge.handle == 0L }
        // The pointer reads as 0 now: a phone started with it would be a plain one.
        assertEquals(PhoneError.Stopped, errorOf(runCatching { bridge.withHandle { pointers += it } }))
        delay(100)
        assertTrue("the Bridge was freed while its pointer was in use", stopping.isActive)
        go.countDown()
        using.await()
        stopping.await()
        assertEquals(PhoneError.Stopped, errorOf(runCatching { bridge.withHandle { pointers += it } }))
        assertEquals(1, pointers.size)
        assertTrue(pointers.single() != 0L)
    }
}
