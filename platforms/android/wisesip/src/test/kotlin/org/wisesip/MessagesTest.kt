package org.wisesip

import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import org.wisesip.internal.CoreEvent

private const val WAIT_MS = 15_000L

/** Plain messages (a SIP MESSAGE) on a [Phone]: against the real Core on the test server, and against a [FakeCore]. */
class MessagesTest {
    private fun account(user: TestServer.User) = Account(user.name, user.password, TestServer.host, TestServer.port)

    @Test
    fun aTextSentToAnotherPhoneArrivesWithItsExactBytesAndTheSenderGetsAReceipt() = runBlocking {
        val a = Phone.register(account(TestServer.a), MediaOptions.Custom)
        val b = Phone.register(account(TestServer.b), MediaOptions.Custom)
        try {
            val body = "привіт 👋".toByteArray(Charsets.UTF_8)
            val received = async(Dispatchers.Default, CoroutineStart.UNDISPATCHED) { b.messages.first() }

            val receipt = withTimeout(WAIT_MS) { a.sendMessage(TestServer.b.name, "text/plain", body) }

            val event = withTimeout(WAIT_MS) { received.await() }
            assertTrue("$event", event is MessageEvent.Received)
            val message = (event as MessageEvent.Received).message
            assertArrayEquals(body, message.body)
            assertEquals("привіт 👋", message.text)
            assertTrue(message.contentType, message.contentType.startsWith("text/plain"))
            assertTrue(message.from, TestServer.a.name in message.from)
            assertFalse(message.isEncrypted)
            assertTrue("${receipt.status}", receipt.status in 200..299)
        } finally {
            a.stop()
            b.stop()
        }
    }

    @Test
    fun anOutcomeThatComesBeforeTheSendRegistersItsWaiterIsStillItsOutcome() = runBlocking {
        val core = FakeCore()
        val phone = Phone(MediaOptions.Custom, null, core, Dispatchers.Default)
        // The outcome is handled by the phone before sendMessage has the id to wait for.
        core.duringSend = { id ->
            core.send(CoreEvent.MessageSent(id, 202))
            val deadline = System.nanoTime() + WAIT_MS * 1_000_000
            while (!phone.holdsMessageOutcome(id)) {
                if (System.nanoTime() > deadline) fail("the phone did not keep the early outcome")
                Thread.sleep(1)
            }
        }
        try {
            val receipt = withTimeout(WAIT_MS) { phone.sendMessage("1003", "text/plain", byteArrayOf(1)) }

            assertEquals(MessageReceipt(MessageId(1), 202), receipt)
        } finally {
            phone.stop()
        }
    }

    @Test
    fun aPhoneThatHasNotRegisteredRefusesToSendWithNotRegistered() = runBlocking {
        // A registrar that never answers: the phone stays registering for the whole test.
        java.net.DatagramSocket(0, java.net.InetAddress.getLoopbackAddress()).use { silent ->
            val phone = Phone(Account(TestServer.a.name, TestServer.a.password, "127.0.0.1", silent.localPort), MediaOptions.Custom)
            try {
                assertEquals(Registration.Registering, phone.registration.value)

                val thrown = assertThrows(PhoneException::class.java) {
                    runBlocking { phone.sendMessage(TestServer.b.name, "text/plain", byteArrayOf(1)) }
                }

                assertEquals(PhoneError.NotRegistered, thrown.error)
            } finally {
                phone.stop()
            }
        }
    }

    @Test
    fun anEmptyBodyIsRefusedWithInvalidArgumentAndNothingIsSent() = runBlocking {
        val a = Phone.register(account(TestServer.a), MediaOptions.Custom)
        val b = Phone.register(account(TestServer.b), MediaOptions.Custom)
        try {
            val first = async(Dispatchers.Default, CoroutineStart.UNDISPATCHED) { b.messages.first() }

            val thrown = assertThrows(PhoneException::class.java) {
                runBlocking { a.sendMessage(TestServer.b.name, "text/plain", ByteArray(0)) }
            }

            assertEquals(PhoneError.InvalidArgument, thrown.error)
            // Nothing went: the first message B hears of is the one sent after.
            withTimeout(WAIT_MS) { a.sendMessage(TestServer.b.name, "text/plain", "after".toByteArray()) }
            val event = withTimeout(WAIT_MS) { first.await() } as MessageEvent.Received
            assertEquals("after", event.message.text)
        } finally {
            a.stop()
            b.stop()
        }
    }

    @Test
    fun aMessageTheFarEndRefusesThrowsMessageFailureWithTheStatusAndTheReason() = runBlocking {
        val core = FakeCore()
        val phone = Phone(MediaOptions.Custom, null, core, Dispatchers.Default)
        core.duringSend = { id -> core.send(CoreEvent.MessageFailed(id, 404, "Not Found")) }
        try {
            val thrown = assertThrows(MessageFailure::class.java) {
                runBlocking { withTimeout(WAIT_MS) { phone.sendMessage("1003", "text/plain", byteArrayOf(1)) } }
            }

            assertEquals(MessageFailure(MessageId(1), 404, "Not Found"), thrown)
        } finally {
            phone.stop()
        }
    }

    @Test
    fun aSendStillWaitingWhenThePhoneStopsFailsWithNoStatus() = runBlocking {
        val core = FakeCore()
        val phone = Phone(MediaOptions.Custom, null, core, Dispatchers.Default)
        val sending = async(Dispatchers.Default) { runCatching { phone.sendMessage("1003", "text/plain", byteArrayOf(1)) } }
        withTimeout(WAIT_MS) { while (core.commands.none { it.startsWith("sendMessage") }) kotlinx.coroutines.delay(5) }

        phone.stop()

        val failure = withTimeout(WAIT_MS) { sending.await() }.exceptionOrNull()
        assertTrue("$failure", failure is MessageFailure)
        assertEquals(null, (failure as MessageFailure).status)
    }
}
