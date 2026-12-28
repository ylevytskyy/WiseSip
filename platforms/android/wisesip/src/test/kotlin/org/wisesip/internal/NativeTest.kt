package org.wisesip.internal

import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import org.wisesip.PhoneError
import org.wisesip.TestServer

private const val WAIT_MS = 15_000L

private fun await(what: String, condition: () -> Boolean) {
    val deadline = System.nanoTime() + WAIT_MS * 1_000_000
    while (!condition()) {
        if (System.nanoTime() > deadline) fail("no $what within $WAIT_MS ms")
        Thread.sleep(10)
    }
}

class NativeTest {
    private companion object {
        const val WS_OK = 0
        const val LOOPS = 15
        const val I420 = 1
        const val RGBA = 5
        const val WS_ERR_INVALID_ARGUMENT = 1
        const val WS_ERR_STOPPED = 2
        const val WS_ERR_NO_SUCH_CALL = 5
        const val WS_ERR_WRONG_STATE = 6
        const val WS_EVENT_REGISTRATION = 1
        const val WS_EVENT_STOPPED = 3
        const val WS_REG_REGISTERED = 2
        const val WS_REG_FAILED = 3
        const val WS_ERR_UNSUPPORTED = 7
        const val WS_EVENT_MESSAGE_SENT = 4
        const val WS_EVENT_MESSAGE_RECEIVED = 6
    }

    private class Seen(
        val kind: Int,
        val regState: Int,
        val messageId: Long = 0,
        val from: String = "",
        val contentType: String = "",
        val body: ByteArray? = null,
        val messageStatus: Int = 0,
        val regReason: String = "",
    )

    /** Keeps what the Core reported; the Core's threads write, the test's thread reads. */
    private open class Recorder : NativeListener {
        val seen = CopyOnWriteArrayList<Seen>()

        override fun onEvent(
            kind: Int, change: Int, regState: Int, regStatus: Int, regExpires: Int, regReason: String,
            callId: Long, direction: Int, state: Int, video: Boolean, held: Boolean, remoteHeld: Boolean,
            answered: Boolean, end: Int, sipStatus: Int, remote: String, reason: String, report: String,
            sipCallId: String, messageId: Long, from: String, displayName: String?, contentType: String,
            body: ByteArray?, date: String?, messageStatus: Int, messageReason: String, safetyNumber: String?,
            iceStream: Int,
        ) {
            seen += Seen(kind, regState, messageId, from, contentType, body, messageStatus, regReason)
        }

        override fun onAudio(callId: Long, samples: ShortArray, sampleRate: Int) = Unit
        override fun onVideo(callId: Long, frame: Long) = Unit

        fun awaitRegistered() = await("a registered event") {
            seen.any { it.kind == WS_EVENT_REGISTRATION && it.regState == WS_REG_REGISTERED }
        }
    }

    private fun start(listener: NativeListener, user: TestServer.User = TestServer.a): Long =
        Native.phoneStart(
            user.name, user.password, TestServer.host, TestServer.port,
            transport = 0, playbackRate = 48_000, outboundProxy = null, toneHz = 0, bridge = 0,
            messageTypes = null, caFile = null, listener = listener,
        )

    @Test
    fun abiVersionIsTwo() {
        assertEquals(2, Native.abiVersion())
    }

    @Test
    fun aPhoneRegistersAndStopsWithTheStoppedEventLast() {
        val recorder = Recorder()
        val phone = start(recorder)
        try {
            recorder.awaitRegistered()
        } catch (e: Throwable) {
            Native.phoneStop(phone)
            throw e
        }

        assertEquals(WS_OK, Native.phoneStop(phone))

        assertEquals(WS_EVENT_STOPPED, recorder.seen.last().kind)
    }

    @Test
    fun aMissingCallAnswersNoSuchCallAndAnEmptyTargetThrowsInvalidArgument() {
        val recorder = Recorder()
        val phone = start(recorder)
        try {
            recorder.awaitRegistered()

            assertEquals(WS_ERR_NO_SUCH_CALL, Native.answer(phone, 7, true))

            val thrown = try {
                Native.dial(phone, "", false)
                null
            } catch (e: NativeException) {
                e
            }
            assertNotNull("dial of an empty target did not throw", thrown)
            assertEquals(WS_ERR_INVALID_ARGUMENT, thrown!!.status)
        } finally {
            assertEquals(WS_OK, Native.phoneStop(phone))
        }
    }

    @Test
    fun aListenerThatThrowsDoesNotStopLaterEvents() {
        val calls = AtomicInteger()
        val thrower = object : Recorder() {
            override fun onEvent(
                kind: Int, change: Int, regState: Int, regStatus: Int, regExpires: Int, regReason: String,
                callId: Long, direction: Int, state: Int, video: Boolean, held: Boolean, remoteHeld: Boolean,
                answered: Boolean, end: Int, sipStatus: Int, remote: String, reason: String, report: String,
                sipCallId: String, messageId: Long, from: String, displayName: String?, contentType: String,
                body: ByteArray?, date: String?, messageStatus: Int, messageReason: String, safetyNumber: String?,
                iceStream: Int,
            ) {
                super.onEvent(
                    kind, change, regState, regStatus, regExpires, regReason, callId, direction, state, video,
                    held, remoteHeld, answered, end, sipStatus, remote, reason, report, sipCallId,
                    messageId, from, displayName, contentType, body, date, messageStatus, messageReason, safetyNumber,
                    iceStream,
                )
                calls.incrementAndGet()
                throw IllegalStateException("the listener refuses event $kind")
            }
        }
        val phone = start(thrower)
        try {
            thrower.awaitRegistered()
        } catch (e: Throwable) {
            Native.phoneStop(phone)
            throw e
        }
        val beforeStop = calls.get()
        assertTrue("the registered event was the first call", beforeStop >= 1)

        assertEquals(WS_OK, Native.phoneStop(phone))

        assertEquals(WS_EVENT_STOPPED, thrower.seen.last().kind)
        assertTrue("no event after the throw: $beforeStop of ${calls.get()}", calls.get() > beforeStop)
        assertEquals(2, Native.abiVersion())
    }


    /**
     * The message part of the event crosses the JNI: a listener of another signature than the one the library calls
     * would hear no event at all (the library logs the failed call and goes on), so this proves the signature too.
     */
    @Test
    fun aMessageReachesTheOtherPhoneWithItsBytesAndTheSenderHearsItsId() {
        val sender = Recorder()
        val receiver = Recorder()
        val a = start(sender, TestServer.a)
        val b = start(receiver, TestServer.b)
        try {
            sender.awaitRegistered()
            receiver.awaitRegistered()
            val body = byteArrayOf(0x68, 0x00, 0x7f, -1, 0x69)

            val id = Native.sendMessage(a, TestServer.b.name, "text/plain", body)

            await("the received message") { receiver.seen.any { it.kind == WS_EVENT_MESSAGE_RECEIVED } }
            await("the sent event") { sender.seen.any { it.kind == WS_EVENT_MESSAGE_SENT } }
            val received = receiver.seen.first { it.kind == WS_EVENT_MESSAGE_RECEIVED }
            assertTrue(received.body!!.contentToString(), body.contentEquals(received.body))
            assertTrue(received.contentType, received.contentType.startsWith("text/plain"))
            assertTrue(received.from, TestServer.a.name in received.from)
            val sent = sender.seen.first { it.kind == WS_EVENT_MESSAGE_SENT }
            assertEquals(id, sent.messageId)
            assertTrue("${sent.messageStatus}", sent.messageStatus in 200..299)
        } finally {
            Native.phoneStop(a)
            Native.phoneStop(b)
        }
    }

    /**
     * `PHONES` is keyed by the phone's address, and an address is reused once a phone is freed: a
     * stop that took its listener out late would take out the listener of the phone that got the
     * address meanwhile. Two threads start and stop phones as fast as they can; each phone's
     * listener is a distinct object that has to stay usable until its own stop returns.
     */
    @Test
    fun twoThreadsStartingAndStoppingPhonesNeverLoseAListener() {
        val failures = CopyOnWriteArrayList<String>()
        val ready = java.util.concurrent.CyclicBarrier(2)
        val threads = listOf(TestServer.a, TestServer.b).mapIndexed { index, user ->
            kotlin.concurrent.thread(name = "phones-$index") {
                ready.await()
                repeat(LOOPS) { round ->
                    try {
                        val recorder = Recorder()
                        val phone = Native.phoneStart(
                            user.name, user.password, TestServer.host, TestServer.port,
                            transport = 0, playbackRate = 48_000, outboundProxy = null, toneHz = 0, bridge = 0,
                            messageTypes = null, caFile = null, listener = recorder,
                        )
                        val status = Native.phoneStop(phone)
                        if (status != WS_OK) failures += "thread $index round $round: stop answered $status"
                        if (recorder.seen.lastOrNull()?.kind != WS_EVENT_STOPPED) {
                            failures += "thread $index round $round: the stopped event was not last"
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

    /**
     * The Core reads `stride * (rows - 1)` plus one row of each plane, so a buffer shorter than
     * that is refused before the Core sees it (a 16-byte buffer for 4096x4096 RGBA used to crash
     * the JVM); one of exactly that length is taken.
     */
    @Test
    fun pushVideoRefusesABufferShorterThanThePictureAndTakesAnExactOne() {
        val recorder = Recorder()
        val phone = start(recorder)
        try {
            val short = java.nio.ByteBuffer.allocateDirect(16)
            assertEquals(
                WS_ERR_INVALID_ARGUMENT,
                Native.pushVideo(phone, RGBA, 4096, 4096, 0, short, 4 * 4096, null, 0, null, 0),
            )
            val rgba = java.nio.ByteBuffer.allocateDirect(4 * 64 * 64)
            assertEquals(WS_OK, Native.pushVideo(phone, RGBA, 64, 64, 0, rgba, 4 * 64, null, 0, null, 0))
            // The last row's padding is not read: a stride of 512 over 64 rows needs 512 * 63 + 256.
            val padded = java.nio.ByteBuffer.allocateDirect(512 * 63 + 4 * 64)
            assertEquals(WS_OK, Native.pushVideo(phone, RGBA, 64, 64, 0, padded, 512, null, 0, null, 0))
            assertEquals(
                WS_ERR_INVALID_ARGUMENT,
                Native.pushVideo(phone, RGBA, 64, 64, 0, java.nio.ByteBuffer.allocateDirect(512 * 63 + 4 * 64 - 1), 512, null, 0, null, 0),
            )
            // I420: the chroma planes count too.
            val luma = java.nio.ByteBuffer.allocateDirect(64 * 64)
            val chroma = java.nio.ByteBuffer.allocateDirect(32 * 32)
            assertEquals(WS_OK, Native.pushVideo(phone, I420, 64, 64, 0, luma, 64, chroma, 32, chroma, 32))
            val shortChroma = java.nio.ByteBuffer.allocateDirect(32 * 32 - 1)
            assertEquals(WS_ERR_INVALID_ARGUMENT, Native.pushVideo(phone, I420, 64, 64, 0, luma, 64, chroma, 32, shortChroma, 32))
        } finally {
            assertEquals(WS_OK, Native.phoneStop(phone))
        }
    }

    private class BridgeRecorder : NativeBridgeListener {
        override fun onAudio(samples: ShortArray, sampleRate: Int) = Unit
        override fun onMode(phone: Long, mode: Int) = Unit
    }

    @Test
    fun aBridgeStartsAndStopsOnceAndAHandleNotLiveIsRefused() {
        val bridge = Native.bridgeStart(8_000, 1_000, BridgeRecorder())
        assertTrue("the handle is zero", bridge != 0L)

        assertEquals(WS_OK, Native.bridgeStop(bridge))

        assertEquals(WS_ERR_STOPPED, Native.bridgeStop(bridge))
        assertEquals(WS_ERR_INVALID_ARGUMENT, Native.bridgeStop(0))
        assertEquals(WS_ERR_STOPPED, Native.bridgeFocusCall(bridge, 0x10, 1))
    }

    @Test
    fun aPhoneOnABridgeRegistersAndTheBridgeStopsOnlyAfterThePhone() {
        val bridge = Native.bridgeStart(8_000, 1_000, BridgeRecorder())
        val recorder = Recorder()
        val phone = Native.phoneStart(
            TestServer.a.name, TestServer.a.password, TestServer.host, TestServer.port,
            transport = 0, playbackRate = 8_000, outboundProxy = null, toneHz = 0, bridge = bridge,
            messageTypes = null, caFile = null, listener = recorder,
        )
        try {
            recorder.awaitRegistered()
            assertEquals(WS_ERR_WRONG_STATE, Native.bridgeStop(bridge))
        } finally {
            assertEquals(WS_OK, Native.phoneStop(phone))
        }

        assertEquals(WS_OK, Native.bridgeStop(bridge))
    }

    @Test
    fun aPhoneNamingABridgeNotLiveIsRefused() {
        val thrown = try {
            Native.phoneStart(
                TestServer.a.name, TestServer.a.password, TestServer.host, TestServer.port,
                transport = 0, playbackRate = 8_000, outboundProxy = null, toneHz = 0, bridge = 0x1000,
                messageTypes = null, caFile = null, listener = Recorder(),
            )
            null
        } catch (e: NativeException) {
            e
        }
        assertNotNull("phoneStart named a bridge that is not live", thrown)
        assertEquals(WS_ERR_INVALID_ARGUMENT, thrown!!.status)
    }

    @Test
    fun aMergeWithAnotherNumberOfCallsThanPhonesIsRefusedBeforeTheCoreReadsThem() {
        val bridge = Native.bridgeStart(8_000, 1_000, BridgeRecorder())
        try {
            assertEquals(WS_ERR_INVALID_ARGUMENT, Native.bridgeMergeCalls(bridge, longArrayOf(1, 2), longArrayOf(1)))
            assertEquals(WS_ERR_INVALID_ARGUMENT, Native.bridgeMergeCalls(bridge, longArrayOf(1), longArrayOf(1, 2)))
            assertEquals(WS_ERR_STOPPED, Native.bridgeMergeCalls(bridge, longArrayOf(0x10), longArrayOf(1)))
        } finally {
            assertEquals(WS_OK, Native.bridgeStop(bridge))
        }
    }

    /** Declared as an SDK would declare a function that its library does not have. */
    private object TooNew {
        external fun notInThisLibrary(): Int
        external fun norThis(phone: Long): Int
    }

    @Test
    fun functionsThatTheLoadedLibraryLacksAreNamedInOneClearError() {
        requireLinked(Native.probes())
        val thrown = org.junit.Assert.assertThrows(UnsatisfiedLinkError::class.java) {
            requireLinked(
                mapOf(
                    "notInThisLibrary" to { TooNew.notInThisLibrary() },
                    "abiVersion" to { Native.abiVersion() },
                    "norThis" to { TooNew.norThis(0) },
                ),
            )
        }
        val text = thrown.message!!
        assertTrue(text, "lacks notInThisLibrary, norThis." in text && "abiVersion" !in text && "same release" in text)
    }

    @Test
    fun everyNativeFunctionIsProbedWhenTheLibraryIsLoaded() {
        val declared = Native::class.java.declaredMethods.filter { java.lang.reflect.Modifier.isNative(it.modifiers) }.map { it.name }
        assertTrue("$declared", "bridgeMergeCalls" in declared)
        assertEquals(declared.sorted(), Native.probes().keys.sorted())
    }

    @Test
    fun theBridgeStatusesHaveTheirOwnErrors() {
        assertEquals(PhoneError.Merged, PhoneError.ofStatus(9))
        assertEquals(PhoneError.NotMerged, PhoneError.ofStatus(10))
    }

    private fun startEncrypted(listener: NativeListener, mediaEncryption: Int, keyExchange: Int): Long =
        Native.phoneStart(
            TestServer.a.name, TestServer.a.password, TestServer.host, TestServer.port,
            transport = 0, playbackRate = 48_000, outboundProxy = null, toneHz = 0, bridge = 0,
            messageTypes = null, caFile = null, e2eKey = null, e2eState = null,
            mediaEncryption = mediaEncryption, keyExchange = keyExchange, listener = listener,
        )

    /** The test server speaks UDP, so an encrypted phone is told that it needs TLS: the setting has arrived. */
    @Test
    fun anEncryptedPhoneWithoutTlsFailsItsRegistrationWithTheReason() {
        for (mediaEncryption in 1..2) {
            for (keyExchange in 0..1) {
                val recorder = Recorder()
                val phone = startEncrypted(recorder, mediaEncryption, keyExchange)
                try {
                    await("a failed registration") {
                        recorder.seen.any { it.kind == WS_EVENT_REGISTRATION && it.regState == WS_REG_FAILED }
                    }
                } finally {
                    assertEquals(WS_OK, Native.phoneStop(phone))
                }
                assertEquals(
                    "media encryption needs SIP over TLS",
                    recorder.seen.first { it.regState == WS_REG_FAILED }.regReason,
                )
            }
        }
    }

    /** The two settings are not mixed up: this pair is encryption off, and the other way round it is on. */
    @Test
    fun aPhoneWithEncryptionOffRegistersWhateverItsKeyExchangeIs() {
        val recorder = Recorder()
        val phone = startEncrypted(recorder, mediaEncryption = 0, keyExchange = 1)
        try {
            recorder.awaitRegistered()
        } finally {
            assertEquals(WS_OK, Native.phoneStop(phone))
        }
    }

    @Test
    fun anUnknownEncryptionSettingIsRefused() {
        for ((mediaEncryption, keyExchange) in listOf(3 to 0, 0 to 2)) {
            val thrown = try {
                Native.phoneStop(startEncrypted(Recorder(), mediaEncryption, keyExchange))
                null
            } catch (e: NativeException) {
                e
            }
            assertNotNull("phoneStart took $mediaEncryption, $keyExchange", thrown)
            assertEquals(WS_ERR_UNSUPPORTED, thrown!!.status)
        }
    }
}
