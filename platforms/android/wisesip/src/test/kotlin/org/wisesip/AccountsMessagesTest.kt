package org.wisesip

import java.security.SecureRandom
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.withTimeoutOrNull
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.wisesip.internal.CoreEvent

private const val WAIT_MS = 30_000L

// The PBX's TLS port (scripts/run-pbx.sh, scripts/verify-tls.sh), as in TlsTest.
private const val TLS_PORT = 5071

// The longest end-to-end text the Core takes over TLS or TCP, in UTF-8 bytes (Swift `textLimitBytes`).
private const val TEXT_LIMIT_BYTES = 548

/** Messaging on [Accounts] (stories 1, 2): its phones' message events, its sends, and what it gives each start. */
@OptIn(ExperimentalCoroutinesApi::class)
class AccountsMessagesTest {
    private val a = Account("2001", "pw", "test")
    private val b = Account("2003", "pw", "test")

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val live = CopyOnWriteArrayList<Accounts>()

    @After
    fun tearDown() = runBlocking {
        for (accounts in live) runCatching { accounts.stop() }
        scope.cancel()
    }

    private class Rig(val accounts: Accounts, val cores: Map<Account, FakeCore>)

    private fun kotlinx.coroutines.test.TestScope.rig(vararg users: Account): Rig {
        val bridge = FakeBridgeCore()
        val cores = users.mapIndexed { i, user -> user to FakeCore().also { it.phoneKey = 100L + i } }.toMap()
        bridge.phoneCores = cores.values.toList()
        val accounts = Accounts(MediaOptions.Custom, null, bridge, { account, _ -> cores.getValue(account) }, UnconfinedTestDispatcher(testScheduler))
        return Rig(accounts, cores)
    }

    private fun kotlinx.coroutines.test.TestScope.collect(accounts: Accounts): MutableList<AccountEvent> {
        val seen = mutableListOf<AccountEvent>()
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { accounts.events.collect { seen += it } }
        return seen
    }

    private fun messagesOf(events: List<AccountEvent>) = events.filterIsInstance<AccountEvent.Message>()

    @Test
    fun aMessageOfAnAccountsPhoneIsAnEventTaggedWithItsAccountAndThePhoneKeepsNone() = runTest {
        val rig = rig(a, b)
        val seen = collect(rig.accounts)
        val phoneA = rig.accounts.add(a)
        rig.accounts.add(b)
        val message = IncomingMessage("sip:2003@test", null, "text/plain", "hi".toByteArray(), null, isEncrypted = false)

        rig.cores.getValue(a).send(CoreEvent.MessageReceived(message))
        rig.cores.getValue(b).send(CoreEvent.EndToEndEvent(MessageEvent.Delivered(MessageId(7))))
        testScheduler.advanceUntilIdle()

        assertEquals(
            listOf(
                AccountEvent.Message(a, MessageEvent.Received(message)),
                AccountEvent.Message(b, MessageEvent.Delivered(MessageId(7))),
            ),
            messagesOf(seen),
        )
        rig.accounts.stop()
        assertEquals(emptyList<MessageEvent>(), phoneA.messages.toList())
    }

    /** What one start was given. */
    private class Started(val account: Account, val messageTypes: List<String>, val endToEnd: EndToEnd?)

    @Test
    fun addGivesItsMessageTypesAndEndToEndToTheStartAndKeepsItsDefaults() = runTest {
        val started = mutableListOf<Started>()
        val bridge = FakeBridgeCore()
        val accounts = Accounts(
            MediaOptions.Custom, null, bridge, { _, _ -> error("the start without message types was used") },
            UnconfinedTestDispatcher(testScheduler),
            startPhoneWith = { account, _, types, endToEnd -> started += Started(account, types, endToEnd); FakeCore() },
        )
        val endToEnd = EndToEnd(ByteArray(32), null) {}

        accounts.add(a)
        accounts.add(b, messageTypes = listOf("text/plain", "application/json"), endToEnd = endToEnd)

        assertEquals(listOf(a, b), started.map { it.account })
        assertEquals(listOf("text/plain"), started[0].messageTypes)
        assertEquals(null, started[0].endToEnd)
        assertEquals(listOf("text/plain", "application/json"), started[1].messageTypes)
        assertTrue(started[1].endToEnd === endToEnd)
        accounts.stop()
    }

    @Test
    fun aMessageWithAContentTypeGoesToTheCoreOfTheNamedAccountAndGetsItsOwnOutcome() = runTest {
        val rig = rig(a, b)
        val coreA = rig.cores.getValue(a)
        val coreB = rig.cores.getValue(b)
        coreA.nextMessageId = 5
        coreB.nextMessageId = 5
        coreA.duringSend = { id -> coreA.send(CoreEvent.MessageSent(id, 202)) }
        coreB.duringSend = { id -> coreB.send(CoreEvent.MessageFailed(id, 404, "Not Found")) }
        rig.accounts.add(a)
        rig.accounts.add(b)

        val receipt = rig.accounts.sendMessage(from = a, to = "2003", contentType = "application/json", body = "{}".toByteArray())
        val failure = runCatching {
            rig.accounts.sendMessage(from = b, to = "2001", contentType = "text/plain", body = "x".toByteArray())
        }.exceptionOrNull()

        assertEquals(MessageReceipt(MessageId(5), 202), receipt)
        assertEquals(MessageFailure(MessageId(5), 404, "Not Found"), failure)
        assertEquals(listOf("sendMessage 2003 application/json 2"), coreA.commands.toList())
        assertEquals(listOf("sendMessage 2001 text/plain 1"), coreB.commands.toList())
        rig.accounts.stop()
    }

    private suspend fun errorOf(send: suspend () -> Unit): PhoneError? =
        (runCatching { send() }.exceptionOrNull() as? PhoneException)?.error

    @Test
    fun aTextFromAnAccountWithoutEndToEndIsWrongStateAndSendsNothing() = runTest {
        val rig = rig(a)
        rig.accounts.add(a)

        assertEquals(PhoneError.WrongState, errorOf { rig.accounts.sendMessage(from = a, to = "2003", text = "hello") })
        assertEquals(emptyList<String>(), rig.cores.getValue(a).commands.toList())
        rig.accounts.stop()
    }

    @Test
    fun anAccountThatIsNotHereIsInvalidArgumentForBothOverloads() = runTest {
        val rig = rig(a)
        rig.accounts.add(a)
        val stranger = Account("9999", "pw", "test")
        val otherDomain = Account("2001", "pw", "elsewhere")

        assertEquals(PhoneError.InvalidArgument, errorOf { rig.accounts.sendMessage(from = stranger, to = "2001", text = "hello") })
        assertEquals(PhoneError.InvalidArgument, errorOf { rig.accounts.sendMessage(stranger, "2001", "text/plain", "x".toByteArray()) })
        assertEquals(PhoneError.InvalidArgument, errorOf { rig.accounts.sendMessage(otherDomain, "2003", "text/plain", "x".toByteArray()) })
        assertEquals(emptyList<String>(), rig.cores.getValue(a).commands.toList())
        rig.accounts.stop()
    }

    @Test
    fun afterStopBothOverloadsThrowStoppedAndNothingReachesACore() = runTest {
        val rig = rig(a)
        rig.accounts.add(a, endToEnd = EndToEnd(ByteArray(32), null) {})
        rig.accounts.stop()

        assertEquals(PhoneError.Stopped, errorOf { rig.accounts.sendMessage(from = a, to = "2003", text = "hello") })
        assertEquals(PhoneError.Stopped, errorOf { rig.accounts.sendMessage(a, "2003", "text/plain", "x".toByteArray()) })
        assertEquals(emptyList<String>(), rig.cores.getValue(a).commands.filter { it.startsWith("send") })
    }

    // MARK: on the real Core

    /** Two users of their own on the test proxy (it takes any name), so no test meets another's identities. */
    private fun users(tag: String): Pair<TestServer.User, TestServer.User> =
        if (TestServer.kind != "testproxy") {
            TestServer.a to TestServer.b
        } else {
            TestServer.User("acc${tag}a", TestServer.a.password) to TestServer.User("acc${tag}b", TestServer.b.password)
        }

    private fun account(user: TestServer.User) = Account(user.name, user.password, TestServer.host, TestServer.port)

    private fun freshKey() = ByteArray(32).also(SecureRandom()::nextBytes)

    private fun endToEnd(save: (ByteArray) -> Unit = {}) = EndToEnd(freshKey(), null, save)

    /** Real [Accounts] whose events are collected from before the first add. */
    private inner class LiveAccounts {
        val accounts = Accounts(MediaOptions.Custom).also { live += it }
        val events = CopyOnWriteArrayList<AccountEvent>()

        init {
            scope.launch(start = CoroutineStart.UNDISPATCHED) { accounts.events.collect { events += it } }
        }

        suspend fun registered(phone: Phone) = withTimeout(WAIT_MS) {
            val reached = phone.registration.first { it !is Registration.Registering }
            assertTrue("$reached", reached is Registration.Registered)
        }

        suspend fun wait(what: String, match: (AccountEvent) -> Boolean): AccountEvent {
            val found = withTimeoutOrNull(WAIT_MS) {
                var event = events.firstOrNull(match)
                while (event == null) {
                    delay(5)
                    event = events.firstOrNull(match)
                }
                event
            }
            return found ?: fail("no $what came; message events: ${messagesOf(events)}") as Nothing
        }
    }

    @Test
    fun aTextBetweenTwoEndToEndAccountsIsReceivedAndDeliveredEachUnderItsAccount() = runBlocking<Unit> {
        val (userA, userB) = users("text")
        val accountA = account(userA)
        val accountB = account(userB)
        val rig = LiveAccounts()
        rig.registered(rig.accounts.add(accountA, endToEnd = endToEnd()))
        rig.registered(rig.accounts.add(accountB, endToEnd = endToEnd()))

        val receipt = withTimeout(WAIT_MS) { rig.accounts.sendMessage(from = accountA, to = userB.name, text = "Привіт 👋") }

        assertTrue("${receipt.status}", receipt.status in 200..299)
        val received = rig.wait("Received at B") { it.account == accountB && (it as? AccountEvent.Message)?.event is MessageEvent.Received }
        val message = ((received as AccountEvent.Message).event as MessageEvent.Received).message
        assertEquals("Привіт 👋", message.text)
        assertTrue(message.isEncrypted)
        rig.wait("Delivered at A") { it == AccountEvent.Message(accountA, MessageEvent.Delivered(receipt.id)) }
    }

    @Test
    fun aSaveThatThrowsOnAnAccountIsAStateSaveFailedEventOfThatAccount() = runBlocking<Unit> {
        val (userA, userB) = users("savefails")
        val accountA = account(userA)
        val rig = LiveAccounts()
        rig.registered(rig.accounts.add(accountA, endToEnd = endToEnd { throw java.io.IOException("disk full") }))
        rig.registered(rig.accounts.add(account(userB), endToEnd = endToEnd()))

        withTimeout(WAIT_MS) { rig.accounts.sendMessage(from = accountA, to = userB.name, text = "the state changes") }

        val failed = rig.wait("StateSaveFailed at A") { it.account == accountA && (it as? AccountEvent.Message)?.event is MessageEvent.StateSaveFailed }
        val cause = ((failed as AccountEvent.Message).event as MessageEvent.StateSaveFailed).cause
        assertTrue("$cause", cause is java.io.IOException)
        assertEquals("disk full", cause.message)
    }

    @Test
    fun aRemovedAccountIsNotHereAnyMoreAndItsPhoneRefusesSendsWithStopped() = runBlocking<Unit> {
        val (userA, userB) = users("removed")
        val accountA = account(userA)
        val rig = LiveAccounts()
        val phone = rig.accounts.add(accountA, endToEnd = endToEnd())
        rig.registered(phone)

        rig.accounts.remove(accountA)

        assertEquals(PhoneError.InvalidArgument, errorOf { rig.accounts.sendMessage(from = accountA, to = userB.name, text = "hello") })
        assertEquals(PhoneError.InvalidArgument, errorOf { rig.accounts.sendMessage(accountA, userB.name, "text/plain", "x".toByteArray()) })
        assertEquals(PhoneError.Stopped, errorOf { phone.sendMessage(userB.name, "hello") })
        assertEquals(PhoneError.Stopped, errorOf { phone.sendMessage(userB.name, "text/plain", "x".toByteArray()) })
    }

    /**
     * The Swift `LiveTextTests` on the Docker PBX over TLS: runs only with `WISESIP_TEST_SERVER_KIND=pbx` and
     * `WISESIP_CA_FILE` (the absolute path of the PBX's `docker/asterisk/tls/ca.pem`), as [TlsTest].
     */
    @Test
    fun overTlsOnThePbxAnEncryptedTextIsDeliveredAndTheLimitIs548Bytes() = runBlocking<Unit> {
        val caFile = System.getenv("WISESIP_CA_FILE")?.takeIf { it.isNotBlank() }
        assumeTrue("set WISESIP_CA_FILE=<root>/docker/asterisk/tls/ca.pem", caFile != null)
        assumeTrue("set WISESIP_TEST_SERVER_KIND=pbx", TestServer.kind == "pbx")
        fun tls(user: TestServer.User) = Account(user.name, user.password, TestServer.host, TLS_PORT, Transport.Tls, caFile = caFile)
        val accountA = tls(TestServer.a)
        val accountB = tls(TestServer.b)
        val rig = LiveAccounts()
        rig.registered(rig.accounts.add(accountA, endToEnd = endToEnd()))
        rig.registered(rig.accounts.add(accountB, endToEnd = endToEnd()))

        suspend fun deliveredFromAToB(text: String) {
            val receipt = withTimeout(WAIT_MS) { rig.accounts.sendMessage(from = accountA, to = TestServer.b.name, text = text) }
            val received = rig.wait("Received at B") {
                it.account == accountB && ((it as? AccountEvent.Message)?.event as? MessageEvent.Received)?.message?.text == text
            }
            assertTrue(((received as AccountEvent.Message).event as MessageEvent.Received).message.isEncrypted)
            rig.wait("Delivered at A") { it == AccountEvent.Message(accountA, MessageEvent.Delivered(receipt.id)) }
        }

        deliveredFromAToB("Привіт 👋")
        val limit = "a".repeat(TEXT_LIMIT_BYTES)
        assertEquals(TEXT_LIMIT_BYTES, limit.toByteArray(Charsets.UTF_8).size)
        deliveredFromAToB(limit)
        val over = "a".repeat(TEXT_LIMIT_BYTES + 1)
        assertEquals(PhoneError.InvalidArgument, errorOf { rig.accounts.sendMessage(from = accountA, to = TestServer.b.name, text = over) })
    }
}
