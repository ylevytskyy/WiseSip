package org.wisesip

import java.io.IOException
import java.security.SecureRandom
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.withTimeoutOrNull
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

private const val WAIT_MS = 30_000L

/** End-to-end text on a [Phone], against the real Core on the test server (story 2). */
class EndToEndTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val phones = CopyOnWriteArrayList<Phone>()

    @After
    fun tearDown() = runBlocking {
        for (phone in phones) runCatching { phone.stop() }
        scope.cancel()
    }

    /** Two users of their own on the test proxy (it takes any name), so no test meets another's identities. */
    private fun users(tag: String): Pair<TestServer.User, TestServer.User> =
        if (TestServer.kind != "testproxy") {
            TestServer.a to TestServer.b
        } else {
            TestServer.User("e2e${tag}a", TestServer.a.password) to TestServer.User("e2e${tag}b", TestServer.b.password)
        }

    private fun account(user: TestServer.User) = Account(user.name, user.password, TestServer.host, TestServer.port)

    private fun freshKey() = ByteArray(32).also(SecureRandom()::nextBytes)

    /** What the app's save was given, in order; with [failWith] every save throws it instead. */
    private class Saved(private val failWith: (() -> Throwable)? = null) {
        val blobs = CopyOnWriteArrayList<ByteArray>()
        val count = AtomicInteger()

        fun endToEnd(key: ByteArray, state: ByteArray? = null) = EndToEnd(key, state) { blob ->
            failWith?.let { throw it() }
            blobs += blob.copyOf()
            count.incrementAndGet()
        }
    }

    /** A phone's messages, collected from its start; [savesSeen] is how many saves its [Saved] had when each came. */
    private inner class Inbox(phone: Phone, private val saved: Saved? = null) {
        val events = CopyOnWriteArrayList<MessageEvent>()
        val savesSeen = CopyOnWriteArrayList<Int>()

        init {
            scope.launch {
                phone.messages.collect {
                    savesSeen += saved?.count?.get() ?: 0
                    events += it
                }
            }
        }

        suspend fun <T : MessageEvent> wait(what: String, match: (MessageEvent) -> Boolean): T {
            val found = withTimeoutOrNull(WAIT_MS) {
                var event = events.firstOrNull(match)
                while (event == null) {
                    delay(5)
                    event = events.firstOrNull(match)
                }
                event
            }
            @Suppress("UNCHECKED_CAST")
            return (found ?: fail("no $what came; events: $events")) as T
        }

        /** How many saves had run when [event] was collected. */
        fun savesAt(event: MessageEvent) = savesSeen[events.indexOf(event)]
    }

    private suspend fun register(user: TestServer.User, endToEnd: EndToEnd?): Phone =
        Phone.register(account(user), MediaOptions.Custom, endToEnd = endToEnd).also { phones += it }

    private suspend fun stop(phone: Phone) {
        phone.stop()
        phones -= phone
    }

    private fun peerIs(user: TestServer.User, peer: String) = peer == user.name || peer.startsWith(user.name + "@")

    @Test
    fun aFirstTextArrivesEncryptedIsDeliveredAndBothTrustTheSameSafetyNumberAfterSaving() = runBlocking {
        val (userA, userB) = users("first")
        val savedA = Saved()
        val savedB = Saved()
        val a = register(userA, savedA.endToEnd(freshKey()))
        val b = register(userB, savedB.endToEnd(freshKey()))
        val inboxA = Inbox(a, savedA)
        val inboxB = Inbox(b, savedB)

        val receipt = withTimeout(WAIT_MS) { a.sendMessage(userB.name, "Привіт 👋") }

        assertTrue("${receipt.status}", receipt.status in 200..299)
        val received = inboxB.wait<MessageEvent.Received>("Received at B") { it is MessageEvent.Received }
        assertEquals("Привіт 👋", received.message.text)
        assertTrue(received.message.isEncrypted)
        assertNotNull(received.message.senderMessageId)
        val delivered = inboxA.wait<MessageEvent.Delivered>("Delivered at A") { it == MessageEvent.Delivered(receipt.id) }
        val trustedA = inboxA.wait<MessageEvent.Trusted>("Trusted at A") { it is MessageEvent.Trusted }
        val trustedB = inboxB.wait<MessageEvent.Trusted>("Trusted at B") { it is MessageEvent.Trusted }
        assertTrue(trustedA.peer, peerIs(userB, trustedA.peer))
        assertTrue(trustedB.peer, peerIs(userA, trustedB.peer))
        assertEquals(trustedA.safetyNumber, trustedB.safetyNumber)
        assertEquals(71, trustedA.safetyNumber.length)
        // Each phone had saved a state before it was told anything.
        for ((inbox, event) in listOf(inboxB to received, inboxA to delivered, inboxA to trustedA, inboxB to trustedB)) {
            assertTrue("no save before $event", inbox.savesAt(event) > 0)
        }
        assertTrue(savedA.blobs.all { it.isNotEmpty() } && savedB.blobs.all { it.isNotEmpty() })
    }

    @Test
    fun aPeerBackWithANewKeyIsHeldUntilAcceptedAndThenTheTextIsDelivered() = runBlocking {
        val (userA, userB) = users("change")
        val a = register(userA, Saved().endToEnd(freshKey()))
        val b1 = register(userB, Saved().endToEnd(freshKey()))
        val inboxA = Inbox(a)
        val inboxB1 = Inbox(b1)
        withTimeout(WAIT_MS) { a.sendMessage(userB.name, "hello B") }
        inboxB1.wait<MessageEvent.Received>("the first text at B") { it is MessageEvent.Received }
        val old = a.safetyNumber(userB.name)
        stop(b1)

        // B comes back as a new identity: a new key and no saved state.
        val b2 = register(userB, Saved().endToEnd(freshKey()))
        val inboxB2 = Inbox(b2)
        scope.launch { runCatching { b2.sendMessage(userA.name, "held until A accepts") } }

        val change = inboxA.wait<MessageEvent.KeyChanged>("KeyChanged at A") { it is MessageEvent.KeyChanged }
        assertTrue(change.peer, peerIs(userB, change.peer))
        assertNotEquals(old, change.safetyNumber)
        val refused = assertThrows(PhoneException::class.java) {
            runBlocking { withTimeout(WAIT_MS) { a.sendMessage(userB.name, "not yet") } }
        }
        assertEquals(PhoneError.WrongState, refused.error)

        withTimeout(WAIT_MS) { a.acceptIdentity(change.peer, change.safetyNumber) }

        val receipt = withTimeout(WAIT_MS) { a.sendMessage(userB.name, "after accepting") }
        inboxA.wait<MessageEvent.Delivered>("Delivered after accepting") { it == MessageEvent.Delivered(receipt.id) }
        val atB2 = inboxB2.wait<MessageEvent.Received>("the text at the new B") { it is MessageEvent.Received }
        assertEquals("after accepting", atB2.message.text)
        assertEquals(change.safetyNumber, a.safetyNumber(userB.name))
    }

    @Test
    fun aPhoneStartedFromItsExportedStateShowsTheSameSafetyNumber() = runBlocking {
        val (userA, userB) = users("export")
        val key = freshKey()
        val a = register(userA, Saved().endToEnd(key))
        val b = register(userB, Saved().endToEnd(freshKey()))
        val inboxB = Inbox(b)
        withTimeout(WAIT_MS) { a.sendMessage(userB.name, "before the export") }
        inboxB.wait<MessageEvent.Received>("the text at B") { it is MessageEvent.Received }
        val before = a.safetyNumber(userB.name)
        val blob = a.exportEndToEndState()
        stop(a)

        val again = register(userA, Saved().endToEnd(key, blob))

        assertEquals(before, again.safetyNumber(userB.name))
    }

    @Test
    fun aStartFromADamagedStateFailsWithInvalidArgument() {
        val (userA, _) = users("damaged")

        val thrown = assertThrows(PhoneException::class.java) {
            Phone(account(userA), MediaOptions.Custom, endToEnd = EndToEnd(freshKey(), ByteArray(64) { it.toByte() }) {})
                .also { phones += it }
        }

        assertEquals(PhoneError.InvalidArgument, thrown.error)
    }

    @Test
    fun aSaveThatThrowsIsToldAsStateSaveFailedWithItsCause() = runBlocking {
        val (userA, userB) = users("savefails")
        val a = register(userA, Saved { IOException("disk full") }.endToEnd(freshKey()))
        register(userB, Saved().endToEnd(freshKey()))
        val inboxA = Inbox(a)

        withTimeout(WAIT_MS) { a.sendMessage(userB.name, "the state changes") }

        val failed = inboxA.wait<MessageEvent.StateSaveFailed>("StateSaveFailed") { it is MessageEvent.StateSaveFailed }
        assertTrue("${failed.cause}", failed.cause is IOException)
        assertEquals("disk full", failed.cause.message)
    }

    @Test
    fun aPhoneWithoutEndToEndRefusesATextWithWrongStateAndTheCoreIsNotCalled() = runBlocking {
        val core = FakeCore()
        val phone = Phone(MediaOptions.Custom, null, core, Dispatchers.Default)
        try {
            val thrown = assertThrows(PhoneException::class.java) { runBlocking { phone.sendMessage("1002", "hi") } }

            assertEquals(PhoneError.WrongState, thrown.error)
            assertEquals(emptyList<String>(), core.commands.toList())
        } finally {
            phone.stop()
        }
    }

    @Test
    fun theKeyAndTheStateShowTheirLengthsOnly() {
        val key = ByteArray(32) { 7 }

        assertEquals("EndToEnd(key=32 bytes, state=100 bytes)", EndToEnd(key, ByteArray(100)) {}.toString())
        assertEquals("EndToEnd(key=32 bytes, state=none)", EndToEnd(key, null) {}.toString())
    }
}
