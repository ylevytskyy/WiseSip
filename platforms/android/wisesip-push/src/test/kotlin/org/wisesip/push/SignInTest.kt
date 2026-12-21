package org.wisesip.push

import com.sun.net.httpserver.HttpExchange
import com.sun.net.httpserver.HttpServer
import java.net.InetSocketAddress
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withContext
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.Timeout
import org.wisesip.Account
import org.wisesip.PhoneException
import org.wisesip.Registration
import org.wisesip.RegistrationFailedException

/** A gateway that keeps one device per user, as the real one does: an enrolment replaces the user's device before it answers. */
private class UserGateway {
    class Hold {
        val reached = CountDownLatch(1)
        val release = CountDownLatch(1)
    }

    class Device(val id: String, val secret: String)

    val devices = ConcurrentHashMap<String, Device>().also { it["1045"] = Device("dev-1", "s3cret") }
    val requests = CopyOnWriteArrayList<String>()

    @Volatile
    var enrolStatus = 201

    @Volatile
    var deleteStatus = 204

    /** The next request with this method has done its work and waits with its answer. */
    val holds = ConcurrentHashMap<String, Hold>()
    private var last = 1
    private val threads = Executors.newCachedThreadPool { Thread(it, "gateway").apply { isDaemon = true } }
    private val server = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0).apply {
        executor = threads
        createContext("/") { exchange -> handle(exchange) }
        start()
    }
    val url: String get() = "http://localhost:${server.address.port}"

    private fun handle(exchange: HttpExchange) {
        val body = String(exchange.requestBody.readBytes())
        val method = exchange.requestMethod
        requests += "$method ${exchange.requestURI.path}"
        val (status, answer) = if (method == "POST") enrol(body) else delete(exchange)
        holds.remove(method)?.let {
            it.reached.countDown()
            it.release.await(20, TimeUnit.SECONDS)
        }
        val bytes = answer.toByteArray()
        exchange.sendResponseHeaders(status, if (bytes.isEmpty()) -1L else bytes.size.toLong())
        if (bytes.isNotEmpty()) exchange.responseBody.use { it.write(bytes) }
        exchange.close()
    }

    @Synchronized
    private fun enrol(body: String): Pair<Int, String> {
        if (enrolStatus != 201) return enrolStatus to ""
        val user = Regex("\"user\"\\s*:\\s*\"([^\"]+)\"").find(body)!!.groupValues[1]
        val device = Device("dev-${++last}", "s3cret-$last")
        devices[user] = device
        return 201 to """{"device_id":"${device.id}","secret":"${device.secret}","sip_proxy":"gw.example:5090","realm":"asterisk"}"""
    }

    @Synchronized
    private fun delete(exchange: HttpExchange): Pair<Int, String> {
        if (deleteStatus != 204) return deleteStatus to ""
        val id = exchange.requestURI.path.substringAfterLast('/')
        val secret = exchange.requestHeaders.getFirst("Authorization")?.removePrefix("Bearer ")
        val user = devices.entries.firstOrNull { it.value.id == id && it.value.secret == secret }?.key ?: return 403 to ""
        devices.remove(user)
        return 204 to ""
    }

    fun stop() {
        holds.values.forEach { it.release.countDown() }
        server.stop(0)
        threads.shutdownNow()
    }
}

/** Whatever becomes of a sign-in, the stored one and the gateway's device agree in the end. */
@OptIn(ExperimentalCoroutinesApi::class)
class SignInTest {
    @get:Rule
    val limit: Timeout = Timeout.seconds(90)

    private val gateways = ArrayList<UserGateway>()
    private val same = Account("1045", "pw", "pbx.example", 5070)
    private val other = Account("1047", "pw1047", "pbx.example", 5070)

    @After
    fun stopGateways() = gateways.forEach { it.stop() }

    private suspend fun TestScope.waitFor(what: String, condition: () -> Boolean) = waitFor({ what }, condition)

    private suspend fun TestScope.waitFor(what: () -> String, condition: () -> Boolean) {
        repeat(150) {
            runCurrent()
            if (condition()) return
            // Real time: the gateway answers on threads of its own.
            withContext(Dispatchers.Default) { delay(20) }
        }
        throw AssertionError("timed out waiting for ${what()}")
    }

    private fun TestScope.signedIn(): Pair<Fixture, UserGateway> {
        val gateway = UserGateway().also { gateways += it }
        val f = Fixture(this, signedIn = true, gatewayUrl = gateway.url)
        f.engine.setForeground(true)
        runCurrent()
        assertEquals(listOf(true), f.cores.map { it.isRunning })
        return f to gateway
    }

    /** User and device, of the store and of the gateway. */
    private fun stored(f: Fixture) = f.store.load()?.let { mapOf(it.account.user to it.deviceId) } ?: emptyMap()
    private fun UserGateway.kept() = devices.mapValues { it.value.id }

    private suspend fun TestScope.assertAgree(name: String, f: Fixture, gateway: UserGateway) {
        f.engine.setForeground(true)
        val phones = { f.accounts.filterIndexed { n, _ -> f.cores[n].isRunning }.map { it.user } }
        waitFor({ "$name: stored ${stored(f)}, gateway ${gateway.kept()}, phones ${phones()}, pending ${f.engine.pending.get()}" }) {
            f.engine.pending.get() == null && stored(f) == gateway.kept() && phones() == stored(f).keys.toList()
        }
        assertEquals("$name: phones at once", 1, f.mostRunning)
        assertEquals("$name: the UIs that are on", phones().size, f.uisOn)
    }

    private suspend fun failure(action: suspend () -> Unit): Throwable? = runCatching { action() }.exceptionOrNull()

    @Test
    fun aSignInWhoseStopOfThePhoneBeforeFailsHasAskedTheGatewayForNothing() = runTest {
        for (account in listOf(same, other)) {
            val (f, gateway) = signedIn()
            f.cores.single().stopsThatFail = 1
            assertTrue(failure { f.engine.signIn(account) } is IllegalStateException)
            assertEquals(listOf(emptyList<String>(), listOf(true)), listOf(gateway.requests.toList(), f.cores.map { it.isRunning }))
            assertAgree("after the stop failed", f, gateway)
            assertEquals(mapOf("1045" to "dev-1"), stored(f))

            assertSame(f.engine.signIn(account), f.phoneState.value)
            assertEquals(mapOf(account.user to "dev-2"), stored(f))
            assertAgree("after the next sign-in", f, gateway)
        }
    }

    @Test
    fun aSignInThatIsCancelledAnywhereLeavesTheStoreAndTheGatewayTheSame() = runTest {
        /** [reach] makes the sign-in stop at a point and says when it is there; [go] lets it on. */
        class Point(val name: String, val keepsOld: Boolean, val reach: (Fixture, UserGateway) -> Pair<() -> Boolean, () -> Unit>)
        fun held(method: String, before: (Fixture) -> Unit = {}): (Fixture, UserGateway) -> Pair<() -> Boolean, () -> Unit> = { f, gateway ->
            before(f)
            val hold = UserGateway.Hold().also { gateway.holds[method] = it }
            Pair({ hold.reached.count == 0L }, { hold.release.countDown() })
        }
        val refused: (Fixture) -> Unit = { it.registration = Registration.Failed(403, "Forbidden") }
        val points = listOf(
            Point("the removal of an earlier sign-out", false, held("DELETE") {
                // As after a sign-out, which has stopped the phone.
                it.engine.setForeground(false)
                runCurrent()
                it.engine.pending.set("dev-1", System.currentTimeMillis())
            }),
            Point("the token", true) { f, _ ->
                val gate = CompletableDeferred<String>()
                var isThere = false
                f.token = { isThere = true; gate.await() }
                Pair({ isThere }, { gate.complete("token") })
            },
            Point("the stop of the phone before", true) { f, _ ->
                val gate = CompletableDeferred<Unit>()
                val core = f.cores.single().also { it.stopGate = gate }
                Pair({ core.isInStop }, { gate.complete(Unit) })
            },
            Point("the enrolment", false, held("POST")),
            Point("the registration", false) { f, _ ->
                f.registration = Registration.Registering
                Pair({ f.cores.size == 2 && f.phoneState.value === f.lastPhone }, {})
            },
            Point("the stop after a refused registration", false) { f, _ ->
                refused(f)
                val gate = CompletableDeferred<Unit>()
                f.onStart = { it.stopGate = gate }
                Pair({ f.cores.size == 2 && f.cores[1].isInStop }, { gate.complete(Unit) })
            },
            Point("the removal after a refused registration, or of the other account's device", false, held("DELETE", refused)),
        )
        val wrong = ArrayList<String>()
        suspend fun check(account: Account, point: Point) {
            val (f, gateway) = signedIn()
            val name = "${account.user}, cancelled in ${point.name}"
            val (isThere, go) = point.reach(f, gateway)
            val signingIn = launch { runCatching { f.engine.signIn(account) } }
            waitFor("$name to be reached", isThere)
            signingIn.cancel()
            runCurrent()
            go()
            waitFor("$name to end") { signingIn.isCompleted }
            f.token = { "fake-token" }
            f.registration = Registration.Registered(120)
            f.onStart = {}
            assertAgree(name, f, gateway)
            assertEquals(name, if (point.keepsOld) mapOf("1045" to "dev-1") else emptyMap(), stored(f))
            // And the next one works.
            f.engine.signIn(account)
            assertEquals(name, setOf(account.user), stored(f).keys)
            assertAgree("$name, then signed in", f, gateway)
        }
        for (account in listOf(same, other)) for (point in points) {
            try {
                check(account, point)
            } catch (e: AssertionError) {
                wrong += "${account.user}, ${point.name}: ${e.message}"
            }
        }
        assertEquals("", wrong.joinToString("\n"))
    }

    @Test
    fun aSignInThatWaitsForAnotherAndIsCancelledChangesNothing() = runTest {
        val (f, gateway) = signedIn()
        val gate = CompletableDeferred<String>()
        f.token = { gate.await() }
        val first = launch { f.engine.signIn(other) }
        runCurrent()
        val second = launch { f.engine.signIn(same) }
        runCurrent()
        second.cancel()
        gate.complete("token")
        first.join()
        assertEquals(mapOf("1047" to "dev-2"), stored(f))
        assertAgree("the first sign-in", f, gateway)
    }

    @Test
    fun aTokenThatCannotBeHadLeavesThePhoneAloneAndAsksTheGatewayForNothing() = runTest {
        val (f, gateway) = signedIn()
        val phone = f.phoneState.value
        f.token = { throw IllegalStateException("no Firebase") }
        assertTrue(failure { f.engine.signIn(same) } is IllegalStateException)
        runCurrent()
        assertSame(phone, f.phoneState.value)
        assertEquals(listOf(true) to emptyList<String>(), f.cores.map { it.isRunning } to gateway.requests.toList())
        assertAgree("without a token", f, gateway)
    }

    @Test
    fun anEnrolmentThatIsRefusedLetsTheSignInBeforeGoOn() = runTest {
        for (account in listOf(same, other)) for (foreground in listOf(true, false)) for (status in listOf(401, 500)) {
            val name = "${account.user}, $status, in the foreground: $foreground"
            val (f, gateway) = signedIn()
            f.engine.setForeground(foreground)
            runCurrent()
            gateway.enrolStatus = status
            val failed = failure { f.engine.signIn(account) }
            assertTrue("$name: $failed", if (status == 401) failed is PhoneException else failed is GatewayStatusException)
            runCurrent()
            assertEquals(name, mapOf("1045" to "dev-1") to mapOf("1045" to "dev-1"), stored(f) to gateway.kept())
            assertEquals("$name: the phones that run", if (foreground) 1 else 0, f.cores.count { it.isRunning })
            assertAgree(name, f, gateway)
        }
    }

    @Test
    fun aSignInWhoseUiCannotBeTurnedOnOrWhosePhoneCannotStartLeavesNothing() = runTest {
        for (account in listOf(same, other)) for (what in listOf("UI", "phone")) {
            val (f, gateway) = signedIn()
            if (what == "UI") f.uiFails = true else f.onStart = { throw PhoneException(org.wisesip.PhoneError.InvalidArgument) }
            val failed = failure { f.engine.signIn(account) }
            assertTrue("$what: $failed", if (what == "UI") failed is IllegalArgumentException else failed is PhoneException)
            assertEquals("$what of ${account.user}", emptyMap<String, String>() to emptyMap<String, String>(), stored(f) to gateway.kept())
            assertNull(f.engine.pending.get())
            if (what == "UI") assertTrue("a phone runs", f.cores.none { it.isRunning } && f.phoneState.value == null)
            f.uiFails = false
            f.onStart = {}
            if (what == "phone") f.cores.last().requestStop() // the stand-in's own, which no phone has
            f.engine.signIn(account)
            assertAgree("$what, then signed in", f, gateway)
        }
    }

    @Test
    fun aSignInThatCannotBeStoredLeavesTheStoreAndTheGatewayTheSame() = runTest {
        val wrong = ArrayList<String>()
        for (case in listOf("same", "other", "first")) for (how in listOf("the Keystore", "the file")) for (confirmed in listOf(true, false)) {
            val name = "$case account, $how, the removal is confirmed: $confirmed"
            val gateway = UserGateway().also { gateways += it }
            if (case == "first") gateway.devices.clear()
            val f = Fixture(this, signedIn = case != "first", gatewayUrl = gateway.url)
            f.engine.setForeground(true)
            runCurrent()
            var failing = true
            val fail = { if (failing) { failing = false; throw IllegalStateException(how) } }
            if (how == "the Keystore") f.store.beforeSave = fail else f.store.afterSave = fail
            if (!confirmed) gateway.deleteStatus = 500
            val account = if (case == "other") other else same
            val failed = failure { f.engine.signIn(account) }
            runCurrent()
            gateway.deleteStatus = 204
            val kept = if (case == "other") mapOf("1045" to "dev-1") else emptyMap()
            val found = listOf(failed?.message, stored(f), f.accounts.filterIndexed { n, _ -> f.cores[n].isRunning }.map { it.user })
            if (found != listOf(how, kept, kept.keys.toList())) wrong += "$name: failure, store, phones: $found"
            // An unconfirmed removal cannot be tried again, as its secret could not be stored.
            val expected = if (confirmed) kept else kept + (account.user to "dev-2")
            if (gateway.kept() != expected) wrong += "$name: gateway ${gateway.kept()}"
            if (confirmed) {
                f.engine.signOut()
                if (gateway.kept().isNotEmpty() || stored(f).isNotEmpty()) wrong += "$name, signed out: gateway ${gateway.kept()}"
            }
            f.engine.signIn(account)
            if (stored(f) != gateway.kept().filterKeys { it == account.user } || f.mostRunning != 1) wrong += "$name, then signed in"
        }
        assertEquals("", wrong.joinToString("\n"))
    }

    /** Nobody catches what escapes a wake: it would end the app's process, and here it fails the test. */
    @Test
    fun aPushWhosePhoneOrUiCannotStartEndsItsWakeAndThrowsNothing() = runTest {
        for (what in listOf("phone", "UI")) {
            val gateway = UserGateway().also { gateways += it }
            val f = Fixture(this, signedIn = true, gatewayUrl = gateway.url)
            if (what == "UI") f.uiFails = true else f.onStart = { throw PhoneException(org.wisesip.PhoneError.InvalidArgument) }
            f.coordinator.onPush(push("call-1@gw"))
            runCurrent()
            assertEquals(what, listOf("service.start call-1@gw", "service.stop"), f.log.filter { it.startsWith("service") })
            if (what == "phone") f.cores.forEach { it.requestStop() } // the stand-in's own, which no phone has
            assertTrue("$what: a phone runs after the wake", f.cores.none { it.isRunning } && f.phoneState.value == null)
            f.uiFails = false
            f.onStart = {}
            f.engine.setForeground(true)
            runCurrent()
            assertEquals(what, 1, f.cores.count { it.isRunning })
            f.engine.setForeground(false)
            runCurrent()
            assertTrue("$what: the wake has not ended", f.cores.none { it.isRunning })
            assertEquals(1, f.mostRunning)
        }
    }

    /** Holds the next one that comes for it, whom a cancellation does not reach: as a thread that is paused just there. */
    private class HeldMutex(private val inner: Mutex = Mutex()) : Mutex by inner {
        var hold: CompletableDeferred<Unit>? = null
        var isHeld = false

        override suspend fun lock(owner: Any?) {
            val gate = hold
            hold = null
            if (gate != null) {
                isHeld = true
                withContext(NonCancellable) { gate.await() }
            }
            check(inner.tryLock(owner)) // free, so that no cancellation is looked at, as in the real one
        }
    }

    /** Several threads are needed for this: here the retry is held between its pause and the lock while another ends it. */
    @Test
    fun aRetryThatIsEndedJustBeforeItHasTheLockDoesNothingToItsSuccessor() = runTest {
        val lock = HeldMutex()
        val f = Fixture(this, signedIn = true, lock = lock)
        f.engine.setForeground(true)
        runCurrent()
        val tries = CopyOnWriteArrayList<Long>()
        val core = f.cores.single()
        core.stopsThatFail = 2
        core.onStopTry = { tries += currentTime }
        val from = currentTime
        f.engine.setForeground(false)
        runCurrent()
        val gate = CompletableDeferred<Unit>()
        lock.hold = gate
        advanceTimeBy(5_001)
        runCurrent()
        assertTrue("the retry is there", lock.isHeld)
        f.engine.setForeground(true) // ends that retry; its stop fails, so there is another one
        runCurrent()
        f.engine.setForeground(false).also { core.stopsThatFail = 1 }
        runCurrent()
        core.stopsThatFail = 0
        val before = tries.size
        gate.complete(Unit)
        runCurrent()
        assertEquals("the retry that was ended has tried", before, tries.size)
        assertTrue("it has stopped the phone", core.isRunning)
        advanceTimeBy(5_001)
        runCurrent()
        assertEquals("its successor has stopped it", before + 1 to false, tries.size to core.isRunning)
        assertEquals(listOf(0L, 5_001L), tries.take(2).map { it - from })
    }

    @Test
    fun aRefusedRegistrationWhoseRemovalTheGatewayDoesNotConfirmIsRemovedLater() = runTest {
        for (account in listOf(same, other)) {
            val (f, gateway) = signedIn()
            f.registration = Registration.Failed(403, "Forbidden")
            gateway.deleteStatus = 500
            assertTrue(failure { f.engine.signIn(account) } is RegistrationFailedException)
            assertEquals("dev-2", f.engine.pending.get())
            assertTrue("no phone for it", f.cores.none { it.isRunning })
            f.registration = Registration.Registered(120)
            gateway.deleteStatus = 204
            f.engine.setForeground(true)
            waitFor("the removal") { f.engine.pending.get() == null }
            assertEquals(emptyMap<String, String>(), stored(f))
            assertTrue("a device is left of ${account.user}", !gateway.devices.containsKey(account.user))
            assertTrue(f.cores.none { it.isRunning })
        }
    }

    /** A phone in the foreground, whose stops fail that often; the times of the tries, from now on. */
    private fun TestScope.failing(failures: Int): Pair<Fixture, MutableList<Long>> {
        val (f, _) = signedIn()
        val tries = CopyOnWriteArrayList<Long>()
        val core = f.cores.single()
        core.stopsThatFail = failures
        core.onStopTry = { tries += currentTime }
        return f to tries
    }

    @Test
    fun aStopThatFailedInTheBackgroundIsTriedAgainAfterAWhileWithNoEvent() = runTest {
        val (f, tries) = failing(failures = 2)
        val from = currentTime
        f.engine.setForeground(false)
        runCurrent()
        advanceTimeBy(4_999)
        runCurrent()
        assertEquals(listOf(0L), tries.map { it - from })
        advanceTimeBy(3_600_000)
        runCurrent()
        assertEquals("the pauses grow", listOf(0L, 5_000L, 15_000L), tries.map { it - from })
        assertNull(f.phoneState.value)
        assertEquals(listOf(false) to 0, f.cores.map { it.isRunning } to f.uisOn)
        assertEquals("the sign-in stays", "dev-1", f.store.load()?.deviceId)
    }

    @Test
    fun aStopThatAlwaysFailsIsTriedLessAndLessOftenAndThenOnlyAtAnEvent() = runTest {
        val (f, tries) = failing(failures = Int.MAX_VALUE)
        f.engine.setForeground(false)
        runCurrent()
        advanceTimeBy(48L * 3_600_000)
        runCurrent()
        val pauses = tries.zipWithNext { a, b -> b - a }
        assertEquals(listOf(5L, 10, 20, 40, 80, 160, 320, 640, 900, 900, 900, 900).map { it * 1_000 }, pauses)
        assertTrue("it has been tried for an hour", tries.last() - tries.first() > 3_600_000)
        f.engine.setForeground(false)
        runCurrent()
        assertEquals(14, tries.size)
        advanceTimeBy(5_001)
        runCurrent()
        assertEquals("from the first pause on", 15, tries.size)
        f.cores.single().stopsThatFail = 0
        advanceTimeBy(3_600_000)
        runCurrent()
        assertNull(f.phoneState.value)
    }

    @Test
    fun aForegroundOrASignInEndsTheRetriesAndStartsThemAnewOnlyIfItsStopFailsToo() = runTest {
        for (signIn in listOf(false, true)) {
            val (f, tries) = failing(failures = 4)
            val from = currentTime
            f.engine.setForeground(false)
            runCurrent()
            advanceTimeBy(15_001) // two more have failed; the next is due 20 s after the second
            runCurrent()
            if (signIn) assertTrue(failure { f.engine.signIn(same) } is IllegalStateException) else f.engine.setForeground(true)
            runCurrent()
            assertEquals(listOf(0L, 5_000L, 15_000L, 15_001L), tries.map { it - from })
            advanceTimeBy(60_000)
            runCurrent()
            assertEquals("the first pause again, and once", listOf(0L, 5_000L, 15_000L, 15_001L, 20_001L), tries.map { it - from })
            if (!signIn) assertEquals(listOf(false, true), f.cores.map { it.isRunning })
        }
    }

    @Test
    fun anEventThatStopsThePhoneEndsTheRetriesAndTheNextFailureHasItsOwn() = runTest {
        val (f, tries) = failing(failures = 3)
        f.engine.setForeground(false)
        runCurrent()
        advanceTimeBy(15_001)
        runCurrent()
        assertEquals(3, tries.size)
        f.engine.setForeground(false) // stops it
        runCurrent()
        assertNull(f.phoneState.value)
        val next = CopyOnWriteArrayList<Long>()
        f.onStart = { it.stopsThatFail = 1; it.onStopTry = { next += currentTime } }
        f.engine.setForeground(true)
        runCurrent()
        val from = currentTime
        f.engine.setForeground(false)
        runCurrent()
        advanceTimeBy(60_000)
        runCurrent()
        assertEquals(listOf(0L, 5_000L), next.map { it - from })
        assertEquals(4, tries.size)
        assertTrue(f.cores.none { it.isRunning })
    }

    /** A push starts the next phone: unlike the foreground, it does not end the retries itself. */
    @Test
    fun theRetriesAreOverOnceThePhoneHasStoppedSoThatTheNextFailureHasAllOfThem() = runTest {
        for (by in listOf("a retry", "an event")) {
            val (f, tries) = failing(failures = if (by == "a retry") 3 else 2)
            f.engine.setForeground(false)
            runCurrent()
            advanceTimeBy(5_001)
            runCurrent()
            if (by == "a retry") advanceTimeBy(30_000) else f.engine.setForeground(false)
            runCurrent()
            assertNull("stopped by $by after ${tries.size} tries", f.phoneState.value)
            val next = CopyOnWriteArrayList<Long>()
            f.onStart = { it.stopsThatFail = 1; it.onStopTry = { next += currentTime } }
            assertTrue(f.engine.phoneForWake() != null)
            val from = currentTime
            f.engine.wakeEnded()
            runCurrent()
            advanceTimeBy(5_001)
            runCurrent()
            assertEquals("after $by", listOf(0L, 5_000L), next.map { it - from })
            assertNull(f.phoneState.value)
        }
    }

    @Test
    fun otherEventsTryAtOnceAndLeaveThePausesAsTheyAre() = runTest {
        val (f, tries) = failing(failures = Int.MAX_VALUE)
        val from = currentTime
        f.engine.setForeground(false)
        runCurrent()
        advanceTimeBy(14_000)
        f.engine.setForeground(false)
        runCurrent()
        advanceTimeBy(30_000)
        runCurrent()
        assertEquals(listOf(0L, 5_000L, 14_000L, 15_000L, 35_000L), tries.map { it - from })
    }

    /** Each try that the gateway does not confirm is counted, and the fifth is the last. */
    @Test
    fun theRetriesOfAStopAskTheGatewayForNothing() = runTest {
        val (f, gateway) = signedIn()
        f.registration = Registration.Failed(403, "Forbidden")
        f.onStart = { it.stopsThatFail = 6 }
        gateway.deleteStatus = 500
        assertTrue(failure { f.engine.signIn(same) } is RegistrationFailedException)
        advanceTimeBy(2L * 3_600_000)
        runCurrent()
        assertTrue("the phone has stopped", f.cores.none { it.isRunning })
        assertEquals(1, gateway.requests.count { it.startsWith("DELETE") })
        assertEquals("dev-2" to 1, f.engine.pending.get() to f.engine.pending.failures())
    }

    @Test
    fun aPhoneWhoseUiNeverTurnsOnIsStartedAgainLessAndLessOften() = runTest {
        val gateway = UserGateway().also { gateways += it }
        val f = Fixture(this, signedIn = true, gatewayUrl = gateway.url)
        val starts = CopyOnWriteArrayList<Long>()
        f.uiFails = true
        f.onStart = { starts += currentTime }
        f.engine.setForeground(true)
        runCurrent()
        advanceTimeBy(48L * 3_600_000)
        runCurrent()
        assertEquals("the pauses", 12, starts.zipWithNext { x, y -> y - x }.count { it >= 5_000 })
        assertEquals("the starts, and the most phones at once", listOf(13, 1), listOf(starts.size, f.mostRunning))
        assertTrue(starts.last() - starts.first() > 3_600_000)
    }
}
