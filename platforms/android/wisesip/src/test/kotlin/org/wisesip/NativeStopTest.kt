package org.wisesip

import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference
import kotlin.concurrent.thread
import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.withTimeoutOrNull
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.wisesip.internal.Native
import org.wisesip.internal.NativeBridgeCore
import org.wisesip.internal.NativeCoreBridge
import org.wisesip.internal.OwnThread

/** Where the native stop of a phone runs, on the real library: nothing that the app or another stop does holds it up. */
class NativeStopTest {
    private val user = Account(TestServer.a.name, TestServer.a.password, TestServer.host, TestServer.port)
    private val release = CountDownLatch(1)
    private val app = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    @After
    fun free() {
        release.countDown()
        app.cancel()
    }

    /** Jobs of the app that block all of Dispatchers.IO (64 threads, or one for each processor), and more that wait. */
    private fun keepDispatchersIoBusy() {
        val threads = maxOf(64, Runtime.getRuntime().availableProcessors())
        val busy = CountDownLatch(threads)
        repeat(threads + 16) {
            app.launch {
                busy.countDown()
                release.await(40, TimeUnit.SECONDS)
            }
        }
        assertTrue(busy.await(5, TimeUnit.SECONDS))
    }

    /** Whether the app's jobs all block still, so that what was measured was measured against them. */
    private fun assertStillBusy() {
        val jobs = app.coroutineContext[Job]!!.children.count { it.isActive }
        assertTrue("$jobs jobs block: this shows nothing", release.count == 1L && jobs >= 64)
    }

    private fun within(body: suspend CoroutineScope.() -> Unit) = runBlocking(Dispatchers.Default) { withTimeout(60_000, body) }

    @Test
    fun aPhoneAndAnAccountsStopAtOnceWhileTheAppKeepsDispatchersIoBusy() = within {
        val phone = Phone(user, MediaOptions.Custom)
        val accounts = Accounts(MediaOptions.Custom)
        accounts.add(Account(TestServer.b.name, TestServer.b.password, TestServer.host, TestServer.port))
        keepDispatchersIoBusy()
        val stopped = withTimeoutOrNull(5_000) { phone.stop() } != null
        val allStopped = withTimeoutOrNull(5_000) { accounts.stop() } != null
        assertStillBusy()
        release.countDown()
        phone.stop()
        accounts.stop()
        assertEquals("the phone and the Accounts stopped", listOf(true, true), listOf(stopped, allStopped))
    }

    @Test
    fun twentyPhonesStoppedAtOnceAreAllInTheirNativeStopAtOnce() = within {
        val inStop = CountDownLatch(PHONES)
        val all = AtomicInteger()
        val phones = List(PHONES) {
            NativeCoreBridge.start(
                user, 48_000,
                nativeStop = { handle ->
                    inStop.countDown()
                    if (inStop.await(5, TimeUnit.SECONDS)) all.incrementAndGet()
                    Native.phoneStop(handle)
                },
            )
        }
        keepDispatchersIoBusy()
        phones.forEach { it.requestStop() }
        val together = inStop.await(5, TimeUnit.SECONDS)
        val missing = inStop.count
        assertStillBusy()
        release.countDown()
        phones.forEach { it.stop() }
        assertTrue("$missing of $PHONES phones were not asked", together)
        assertEquals(PHONES, all.get())
    }

    @Test
    fun nativeStopsThatHangHoldUpNoOtherPhonesStop() = within {
        val inStop = CountDownLatch(PHONES)
        val comeBack = CountDownLatch(1)
        val hung = List(PHONES) {
            NativeCoreBridge.start(
                user, 48_000,
                nativeStop = { handle ->
                    inStop.countDown()
                    comeBack.await(40, TimeUnit.SECONDS)
                    Native.phoneStop(handle)
                },
            )
        }
        val other = NativeCoreBridge.start(user, 48_000)
        keepDispatchersIoBusy()
        hung.forEach { it.requestStop() }
        val allHang = inStop.await(5, TimeUnit.SECONDS)
        val stopped = withTimeoutOrNull(5_000) { other.stop() } != null
        assertStillBusy()
        comeBack.countDown()
        release.countDown()
        hung.forEach { it.stop() }
        other.stop()
        assertEquals("all others hang, and this one stopped", listOf(true, true), listOf(allHang, stopped))
    }

    @Test
    fun aStopThatACallbackOfTheCoreAsksForDoesNotRunOnItsThread() = within {
        val status = AtomicInteger(-1)
        val stopThread = AtomicReference<Thread>()
        val callbackThread = AtomicReference<Thread>()
        val asked = CountDownLatch(1)
        val bridge = NativeBridgeCore.start(48_000, 1_000)
        val phone = NativeCoreBridge.start(
            user, 48_000, bridge = bridge.handle,
            nativeStop = { handle ->
                stopThread.set(Thread.currentThread())
                Native.phoneStop(handle).also { status.set(it) }
            },
        )
        val failures = CopyOnWriteArrayList<Throwable>()
        bridge.onAudio = { _, _ ->
            if (callbackThread.compareAndSet(null, Thread.currentThread())) {
                try {
                    phone.requestStop()
                } catch (e: Throwable) {
                    failures += e
                }
                asked.countDown()
            }
        }
        assertTrue(asked.await(5, TimeUnit.SECONDS))
        phone.stop()
        bridge.stop()
        assertEquals(emptyList<Throwable>(), failures.toList())
        assertTrue("the stop ran on the Core's thread", stopThread.get() !== callbackThread.get())
        assertEquals("the Core refused the stop", 0, status.get())
    }

    /** Cannot make its first [failures] threads; [before] runs at each of those. */
    private class NoThread(failures: Int, private val before: () -> Unit = {}) : CoroutineDispatcher() {
        private val left = AtomicInteger(failures)

        override fun dispatch(context: CoroutineContext, block: Runnable) {
            if (left.getAndDecrement() <= 0) return OwnThread.dispatch(context, block)
            before()
            throw OutOfMemoryError(NO_THREAD)
        }
    }

    /** Runs [body]; nothing may reach the uncaught exception handler meanwhile. */
    private fun nothingUncaught(body: suspend CoroutineScope.() -> Unit) = within {
        val uncaught = CopyOnWriteArrayList<Throwable>()
        val handler = Thread.getDefaultUncaughtExceptionHandler()
        Thread.setDefaultUncaughtExceptionHandler { _, e -> uncaught += e }
        try {
            body()
        } finally {
            Thread.setDefaultUncaughtExceptionHandler(handler)
        }
        assertEquals("uncaught", emptyList<Throwable>(), uncaught.toList())
    }

    /** "ok", "no thread" for a failure that comes from the thread that could not be made, "waits" after 3 s, or the failure. */
    private suspend fun outcome(stop: suspend () -> Unit): String {
        val result = withTimeoutOrNull(3_000) { runCatching { stop() } } ?: return "waits"
        val failure = result.exceptionOrNull() ?: return "ok"
        val causes = generateSequence(failure) { it.cause }.take(5)
        return if (causes.any { it is OutOfMemoryError && it.message == NO_THREAD }) "no thread" else "$failure"
    }

    @Test
    fun aThreadThatCannotBeMadeFailsTheStopAndTheNextOneTriesAgainAndStopsThePhoneOnce() = nothingUncaught {
        val natives = AtomicInteger()
        fun core(failures: Int) = NativeCoreBridge.start(
            user, 48_000, nativeStop = { natives.incrementAndGet(); Native.phoneStop(it) }, stopOn = NoThread(failures),
        )
        val bare = core(2)
        assertEquals(
            listOf("no thread", "no thread"), listOf(outcome { bare.requestStop() }, outcome { bare.stop() }),
        )
        bare.setMuted(true) // still runs, so its commands are taken
        assertEquals(listOf("ok", "ok", "ok"), List(3) { if (it == 1) outcome { bare.requestStop() } else outcome { bare.stop() } })
        assertEquals("native stops", 1, natives.getAndSet(0))

        val phone = Phone(MediaOptions.Custom, null, core(2), Dispatchers.Default)
        assertEquals(
            listOf("no thread", "no thread", "ok", "ok"),
            listOf(outcome { phone.close() }, outcome { phone.stop() }, outcome { phone.stop() }, outcome { phone.stop() }),
        )
        assertEquals("native stops", 1, natives.get())
    }

    @Test
    fun aThreadThatCannotBeMadeIsTheResultOfARemovalAndOfAStopOfAllWhichCanBeTriedAgain() = nothingUncaught {
        for (removing in listOf(true, false)) {
            val natives = AtomicInteger()
            val accounts = Accounts(
                MediaOptions.Custom, null, NativeBridgeCore.start(48_000, 1_000),
                { account, handle ->
                    NativeCoreBridge.start(
                        account, 48_000, bridge = handle,
                        nativeStop = { natives.incrementAndGet(); Native.phoneStop(it) }, stopOn = NoThread(1),
                    )
                },
                Dispatchers.Default,
            )
            accounts.add(user)
            val first = outcome { if (removing) accounts.remove(user) else accounts.stop() }
            assertEquals("removing: $removing", listOf("no thread", "ok", "ok"), listOf(first) + List(2) { outcome { accounts.stop() } })
            assertEquals("native stops", 1, natives.get())
        }
    }

    @Test
    fun everyStopThatWaitsGetsTheFailureAndOneWhoseWorkHasBegunIsNotTriedAgain() = nothingUncaught {
        val natives = AtomicInteger()
        val inside = CountDownLatch(1)
        val fail = CountDownLatch(1)
        val core = NativeCoreBridge.start(
            user, 48_000, nativeStop = { natives.incrementAndGet(); Native.phoneStop(it) },
            stopOn = NoThread(1) { inside.countDown(); fail.await(5, TimeUnit.SECONDS) },
        )
        val outcomes = CopyOnWriteArrayList<String>()
        val first = thread(isDaemon = true) { outcomes += runBlocking { outcome { core.requestStop() } } }
        assertTrue(inside.await(5, TimeUnit.SECONDS))
        val others = List(3) { thread(isDaemon = true) { outcomes += runBlocking { outcome { core.stop() } } } }
        Thread.sleep(200) // they wait for the try that is about to fail
        fail.countDown()
        (others + first).forEach { it.join(6_000) }
        assertEquals(List(4) { "no thread" }, outcomes.toList())
        assertEquals(listOf("ok", 1), listOf(outcome { core.stop() }, natives.getAndSet(0)))

        val runsFirst = object : CoroutineDispatcher() {
            override fun dispatch(context: CoroutineContext, block: Runnable) {
                thread(isDaemon = true) { block.run() }.join()
                throw OutOfMemoryError(NO_THREAD)
            }
        }
        val begun = NativeCoreBridge.start(
            user, 48_000, nativeStop = { natives.incrementAndGet(); Native.phoneStop(it) }, stopOn = runsFirst,
        )
        assertEquals(listOf("ok", "ok", 1), listOf(outcome { begun.requestStop() }, outcome { begun.stop() }, natives.get()))
    }

    @Test
    fun whateverRacesEveryStopEndsAndThePhoneIsStoppedOnce() = nothingUncaught {
        repeat(40) { round ->
            val natives = AtomicInteger()
            val core = NativeCoreBridge.start(
                user, 48_000, nativeStop = { natives.incrementAndGet(); Native.phoneStop(it) },
                stopOn = NoThread(round % 7) { if (round % 2 == 0) Thread.yield() },
            )
            val outcomes = CopyOnWriteArrayList<String>()
            val threads = List(4) { n ->
                thread(isDaemon = true) {
                    repeat(3) { outcomes += runBlocking { outcome { if ((n + it) % 2 == 0) core.stop() else core.requestStop() } } }
                }
            }
            threads.forEach { it.join(30_000) }
            assertEquals("round $round: $outcomes", emptyList<String>(), outcomes.filter { it != "ok" && it != "no thread" })
            var last = outcome { core.stop() }
            repeat(7) { if (last == "no thread") last = outcome { core.stop() } }
            assertEquals("round $round", listOf("ok", 1), listOf(last, natives.get()))
        }
    }

    @Test
    fun aNativeStopThatThrowsIsTheResultOfTheStop() = nothingUncaught {
        val handles = CopyOnWriteArrayList<Long>()
        val core = NativeCoreBridge.start(user, 48_000, nativeStop = { handles += it; throw UnsatisfiedLinkError("the stop") })
        val failure = runCatching { core.stop() }.exceptionOrNull()
        handles.forEach { Native.phoneStop(it) }
        assertEquals("the stop", generateSequence(failure) { it.cause }.lastOrNull()?.message)
        assertEquals(1, handles.size)
    }

    private companion object {
        const val NO_THREAD = "unable to create native thread"
        const val PHONES = 20
    }
}
