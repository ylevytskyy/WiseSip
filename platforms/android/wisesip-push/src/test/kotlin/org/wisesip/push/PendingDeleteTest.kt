package org.wisesip.push

import com.sun.net.httpserver.HttpExchange
import com.sun.net.httpserver.HttpServer
import java.io.IOException
import java.net.InetSocketAddress
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withContext
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import org.wisesip.Account
import org.wisesip.Phone
import org.wisesip.Registration
import org.wisesip.RegistrationFailedException
import org.wisesip.internal.CoreEvent

/**
 * A gateway that answers every DELETE with [deleteStatus] and records "METHOD path authorization"; with [enrols] it
 * answers a POST with a new device, dev-9.
 */
private class DeleteGateway(var deleteStatus: Int, private val enrols: Boolean = false) {
    val requests = CopyOnWriteArrayList<String>()
    private val server = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0).apply {
        createContext("/") { exchange -> handle(exchange) }
        start()
    }
    val url: String get() = "http://localhost:${server.address.port}"

    private fun handle(exchange: HttpExchange) {
        exchange.requestBody.readBytes()
        requests += "${exchange.requestMethod} ${exchange.requestURI.path} ${exchange.requestHeaders.getFirst("Authorization") ?: ""}".trim()
        if (enrols && exchange.requestMethod == "POST") {
            val answer = """{"device_id":"dev-9","secret":"s3cret-9","sip_proxy":"gw.example:5090","realm":"asterisk"}""".toByteArray()
            exchange.sendResponseHeaders(201, answer.size.toLong())
            exchange.responseBody.use { it.write(answer) }
        } else {
            exchange.sendResponseHeaders(deleteStatus, -1)
        }
        exchange.close()
    }

    fun stop() = server.stop(0)
}

@OptIn(ExperimentalCoroutinesApi::class)
class PendingDeleteTest {
    private val gateways = ArrayList<DeleteGateway>()

    @After
    fun stopGateways() = gateways.forEach { it.stop() }

    private fun gateway(deleteStatus: Int, enrols: Boolean = false) =
        DeleteGateway(deleteStatus, enrols).also { gateways += it }

    private suspend fun waitFor(condition: () -> Boolean) {
        repeat(100) {
            if (condition()) return
            // Real time: the gateway answers on a thread of its own.
            withContext(Dispatchers.Default) { delay(50) }
        }
        fail("the condition did not become true within 5 s")
    }

    @Test
    fun aSignOutTheGatewayDoesNotConfirmKeepsTheSecretAndEachLaunchRetriesItUntilTheGatewayAnswers() = runTest {
        val down = gateway(500)
        val f = Fixture(this, signedIn = true, gatewayUrl = down.url)
        try {
            f.engine.signOut()
            fail("a refused removal did not make signOut throw")
        } catch (_: Exception) {
        }
        assertEquals(listOf("DELETE /v1/devices/dev-1 Bearer s3cret"), down.requests.toList())
        assertEquals("the secret is kept", "dev-1", f.store.load()?.deviceId)
        assertEquals("the record is kept", "dev-1", f.engine.pending.get())
        assertNull(f.phoneState.value)

        fun launch(url: String) = PushEngine(
            gateway = GatewayClient(url, debuggable = true),
            store = f.store,
            tokens = { "fake-token" },
            phones = f.phones,
            ui = f.ui,
            phoneState = MutableStateFlow<Phone?>(null),
            scope = backgroundScope,
            pending = f.engine.pending,
        )
        // A launch while the gateway still refuses: tried again, kept again, and no phone for a signed-out account.
        val second = launch(down.url)
        second.setForeground(true)
        waitFor { down.requests.size >= 2 }
        assertEquals("dev-1", f.store.load()?.deviceId)
        assertEquals("no phone starts while the removal is pending", 0, f.accounts.size)

        // A launch when the gateway answers: one DELETE with the secret, then the sign-in is forgotten.
        val up = gateway(204)
        val third = launch(up.url)
        third.setForeground(true)
        waitFor { f.store.load() == null && f.engine.pending.get() == null }
        assertEquals(listOf("DELETE /v1/devices/dev-1 Bearer s3cret"), up.requests.toList())
        assertEquals(0, f.accounts.size)
    }

    @Test
    fun aRecordTheGatewayFailedToConfirmFiveTimesNoLongerBlocksSignIn() = runTest {
        val down = gateway(500, enrols = true)
        val f = Fixture(this, signedIn = true, gatewayUrl = down.url)
        val account = Account("1045", "pw1045", "pbx.example", 5070)
        try {
            f.engine.signOut()
            fail("a refused removal did not make signOut throw")
        } catch (_: Exception) {
        }
        // Each try the gateway does not confirm (a sign-in, or the engine's own retry) is counted; the fifth is the last: after
        // it the record no longer blocks the sign-in, and the gateway is not asked a sixth time.
        var signedIn = false
        for (attempt in 1..10) {
            try {
                f.engine.signIn(account)
                signedIn = true
                break
            } catch (_: IOException) {
            }
        }
        assertTrue("the record still blocks the sign-in after 10 tries", signedIn)
        assertNull("the old record is dropped", f.engine.pending.get())
        assertEquals("dev-9", f.store.load()?.deviceId)
        assertEquals(5, down.requests.count { it.startsWith("DELETE") })
    }

    @Test
    fun aRecordOlderThanSevenDaysNoLongerBlocksSignInAndTheGatewayIsNotAskedAgain() = runTest {
        val down = gateway(500, enrols = true)
        val f = Fixture(this, signedIn = true, gatewayUrl = down.url)
        val day = 24L * 3600 * 1000
        val pending = MemoryPendingDelete()
        pending.set("dev-1", 0L)
        val engine = PushEngine(
            gateway = GatewayClient(down.url, debuggable = true),
            store = f.store,
            tokens = { "fake-token" },
            phones = f.phones,
            ui = f.ui,
            phoneState = MutableStateFlow<Phone?>(null),
            scope = backgroundScope,
            pending = pending,
            clock = { 8 * day },
        )
        engine.signIn(Account("1045", "pw1045", "pbx.example", 5070))
        assertNull("the old record is dropped", pending.get())
        assertEquals("dev-9", f.store.load()?.deviceId)
        assertEquals(0, down.requests.count { it.startsWith("DELETE") })
    }

    @Test
    fun aStatusOfTheGatewayIsAnExceptionThatCarriesItAndOnlyA403OrA404EndsThePendingRemoval() = runTest {
        val odd = gateway(409)
        try {
            GatewayClient(odd.url, debuggable = true).delete("dev-1", "s3cret")
            fail("a 409 did not throw")
        } catch (e: GatewayStatusException) {
            assertEquals(409, e.status)
        }
        for (final in listOf(403, 404)) {
            val gone = gateway(final)
            val f = Fixture(this, signedIn = true, gatewayUrl = gone.url)
            f.engine.signOut()
            assertNull("a $final is final", f.store.load())
            assertNull(f.engine.pending.get())
        }
    }
}

/**
 * A phone whose stop fails (there was no thread for it) runs on, with its devices closed for good: it is kept until a
 * later stop succeeds, is used for nothing else, and no other phone starts beside it. An exception that escapes a
 * coroutine of the engine fails the test.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class PhoneStopFailureTest {
    private val gateway = DeleteGateway(204, enrols = true)
    private val other = Account("1047", "pw1047", "pbx.example", 5070)

    @After
    fun stopGateway() = gateway.stop()

    /** A phone runs in the foreground; its next stop fails. */
    private fun kotlinx.coroutines.test.TestScope.running(failures: Int = 1): Fixture {
        val f = Fixture(this, signedIn = true, gatewayUrl = gateway.url)
        f.engine.setForeground(true)
        runCurrent()
        assertEquals(listOf(true), f.cores.map { it.isRunning })
        f.cores.single().stopsThatFail = failures
        return f
    }

    private fun Fixture.assertKept(phone: Phone?) {
        assertSame("the phone is kept", phone, phoneState.value)
        assertEquals("the phones that run", listOf(true), cores.map { it.isRunning })
        assertEquals("it still rings, as it still runs", 1, uisOn)
    }

    private fun Fixture.assertNone() {
        assertNull(phoneState.value)
        assertTrue("a phone still runs", cores.none { it.isRunning })
        assertEquals(0, uisOn)
        assertEquals("phones at once", 1, mostRunning)
    }

    private suspend fun failure(action: suspend () -> Unit): Throwable? = runCatching { action() }.exceptionOrNull()

    @Test
    fun aSignOutWhoseStopFailsKeepsThePhoneAndTheSignInAndCanBeCalledAgain() = runTest {
        val f = running()
        val phone = f.phoneState.value
        assertTrue(failure { f.engine.signOut() } is IllegalStateException)
        f.assertKept(phone)
        assertNull("the sign-out has not begun at the gateway", f.engine.pending.get())
        assertEquals("dev-1" to 0, f.store.load()?.deviceId to gateway.requests.size)

        assertNull(failure { f.engine.signOut() })
        f.assertNone()
        assertNull(f.store.load())
        assertNull(f.engine.pending.get())
        assertEquals(listOf("DELETE /v1/devices/dev-1 Bearer s3cret"), gateway.requests.toList())
    }

    @Test
    fun aSignInWhoseStopOfThePhoneBeforeFailsLeavesNothingNewAndCanBeCalledAgain() = runTest {
        val f = running()
        val phone = f.phoneState.value
        assertTrue(failure { f.engine.signIn(other) } is IllegalStateException)
        f.assertKept(phone)
        assertEquals("dev-1", f.store.load()?.deviceId)
        assertEquals("the gateway has been asked for nothing", emptyList<String>(), gateway.requests.toList())

        val next = f.engine.signIn(other)
        assertSame(next, f.phoneState.value)
        assertEquals(listOf(false, true), f.cores.map { it.isRunning })
        assertEquals("1047", f.accounts.last().user)
        assertEquals(listOf(1, 1), listOf(f.mostRunning, f.uisOn))
    }

    @Test
    fun aStopThatFailsAfterARefusedRegistrationHidesNeitherThatNorKeepsTheSignIn() = runTest {
        val f = Fixture(this, signedIn = false, gatewayUrl = gateway.url)
        f.registration = Registration.Failed(403, "Forbidden")
        f.onStart = { it.stopsThatFail = 1 }
        val failed = failure { f.engine.signIn(other) }!!
        assertTrue("$failed", failed is RegistrationFailedException)
        assertEquals("what else failed", listOf(IllegalStateException::class), failed.suppressed.map { it::class })
        assertNull(f.store.load())
        assertEquals("DELETE /v1/devices/dev-9 Bearer s3cret-9", gateway.requests.last())
        assertEquals(listOf(true), f.cores.map { it.isRunning })

        f.engine.setForeground(true)
        runCurrent()
        f.assertNone()
    }

    @Test
    fun aStopThatFailsInTheBackgroundIsTriedAgainThereAndAtTheNextEvent() = runTest {
        for (occasion in listOf("background", "a call", "a wake that ends")) {
            val f = running()
            val phone = f.phoneState.value
            f.engine.setForeground(false)
            runCurrent()
            f.assertKept(phone)
            when (occasion) {
                "background" -> f.engine.setForeground(false)
                // It could have no sound: the phone stops, and its caller is told.
                "a call" -> f.cores.single().send(CoreEvent.CallChanged(incoming("call-1@gw")))
                else -> f.engine.wakeEnded()
            }
            runCurrent()
            f.assertNone()
            assertEquals(occasion, "dev-1", f.store.load()?.deviceId)
        }
    }

    @Test
    fun theForegroundAfterAStopThatFailedStopsThatPhoneAndOnlyThenStartsAnother() = runTest {
        val f = running(failures = 2)
        val phone = f.phoneState.value
        f.engine.setForeground(false)
        runCurrent()
        f.assertKept(phone)
        f.engine.setForeground(true)
        runCurrent()
        f.assertKept(phone)
        f.engine.setForeground(true)
        runCurrent()
        assertEquals(listOf(false, true), f.cores.map { it.isRunning })
        val next = f.phoneState.value
        assertTrue("a phone with its devices closed is used again", next != null && next !== phone)
        f.engine.setForeground(true)
        runCurrent()
        assertSame("the new one stays", next, f.phoneState.value)
        assertEquals(listOf(2, 1, 1), listOf(f.cores.size, f.mostRunning, f.uisOn))
    }

    @Test
    fun aWakeAfterAStopThatFailedGetsANewPhoneOrNone() = runTest {
        val f = running(failures = 2)
        val phone = f.phoneState.value
        f.engine.setForeground(false)
        runCurrent()
        assertNull("the stop fails again", f.engine.phoneForWake())
        f.assertKept(phone)
        val next = f.engine.phoneForWake()
        assertTrue(next != null && next !== phone)
        assertSame(next, f.phoneState.value)
        assertEquals(listOf(false, true), f.cores.map { it.isRunning })
        assertEquals(1, f.mostRunning)
    }

    @Test
    fun aSignOutThatIsCancelledInItsStopKeepsThePhoneWhichStopsBeforeAnotherStarts() = runTest {
        val f = running(failures = 0)
        val phone = f.phoneState.value
        val gate = CompletableDeferred<Unit>()
        f.cores.single().stopGate = gate
        val signingOut = launch { f.engine.signOut() }
        runCurrent()
        signingOut.cancel()
        runCurrent()
        assertTrue(signingOut.isCancelled && signingOut.isCompleted)
        f.assertKept(phone)
        assertNull(f.engine.pending.get())

        f.engine.setForeground(true)
        runCurrent()
        f.assertKept(phone)
        gate.complete(Unit)
        runCurrent()
        assertEquals(listOf(false, true), f.cores.map { it.isRunning })
        assertEquals(listOf(1, 1), listOf(f.mostRunning, f.uisOn))
        assertNull(failure { f.engine.signOut() })
        f.assertNone()
        assertNull(f.store.load())
    }

    /** What [PushEngine] lets pass here would end the app's process. */
    @Test
    fun aPhoneWhoseUiCannotBeTurnedOnIsNotLostAndNoSecondOneStartsBesideIt() = runTest {
        val f = Fixture(this, signedIn = true, gatewayUrl = gateway.url)
        f.uiFails = true
        repeat(3) {
            f.engine.setForeground(true)
            runCurrent()
            assertEquals("the phones that run", 1, f.cores.count { it.isRunning })
        }
        f.uiFails = false
        f.engine.setForeground(true)
        runCurrent()
        assertEquals("one phone, with its UI", listOf(1, 1), listOf(f.cores.count { it.isRunning }, f.uisOn))
        f.engine.setForeground(false)
        runCurrent()
        f.assertNone()
    }
}
