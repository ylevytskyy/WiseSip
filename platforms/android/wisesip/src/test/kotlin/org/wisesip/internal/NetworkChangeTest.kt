package org.wisesip.internal

import java.util.concurrent.atomic.AtomicInteger
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertThrows
import org.junit.Test

/** A device that changes its network, down to the registration that a phone sends from there. */
class NetworkChangeTest {
    private companion object {
        const val WS_OK = 0
        const val WS_ERR_INVALID_ARGUMENT = 1
        const val WS_ERR_WRONG_STATE = 6
        const val WS_ERR_UNSUPPORTED = 7
        const val WS_EVENT_REGISTRATION = 1
        const val WS_REG_REGISTERED = 2
    }

    private class Registrations : NativeListener {
        val seen = AtomicInteger()

        override fun onEvent(
            kind: Int, change: Int, regState: Int, regStatus: Int, regExpires: Int, regReason: String,
            callId: Long, direction: Int, state: Int, video: Boolean, held: Boolean, remoteHeld: Boolean,
            answered: Boolean, end: Int, sipStatus: Int, remote: String, reason: String, report: String,
            sipCallId: String, messageId: Long, from: String, displayName: String?, contentType: String,
            body: ByteArray?, date: String?, messageStatus: Int, messageReason: String, safetyNumber: String?,
            iceStream: Int,
        ) {
            if (kind == WS_EVENT_REGISTRATION && regState == WS_REG_REGISTERED) seen.incrementAndGet()
        }

        override fun onAudio(callId: Long, samples: ShortArray, sampleRate: Int) = Unit
        override fun onVideo(callId: Long, frame: Long) = Unit
    }

    private fun start(port: Int, networkChanges: Int, listener: NativeListener): Long = Native.phoneStart(
        "7", "pw", "127.0.0.1", port, transport = 0, playbackRate = 48_000, outboundProxy = null, toneHz = 0, bridge = 0,
        messageTypes = null, caFile = null, e2eKey = null, e2eState = null, mediaEncryption = 0, keyExchange = 0,
        ice = 0, iceKinds = IntArray(0), iceHosts = emptyArray(), icePorts = IntArray(0), iceUsers = emptyArray(),
        icePasswords = emptyArray(), networkChanges = networkChanges, listener = listener,
    )

    @Test
    fun aPhoneThatFollowsTheDeviceRegistersFromTheOtherNetwork() {
        SipServer().use { sip ->
            val events = Registrations()
            val phone = start(sip.port, 1, events)
            try {
                await("a registered phone") { events.seen.get() == 1 }
                val before = sip.contacts.last()
                assertEquals(WS_OK, Native.networkChanged(phone))
                await("another registration") { events.seen.get() == 2 }
                assertNotEquals(before, sip.contacts.last())
            } finally {
                assertEquals(WS_OK, Native.phoneStop(phone))
            }
        }
    }

    @Test
    fun aPhoneThatDoesNotIsNotMoved() {
        SipServer().use { sip ->
            val events = Registrations()
            val phone = start(sip.port, 0, events)
            try {
                await("a registered phone") { events.seen.get() == 1 }
                assertEquals(WS_ERR_WRONG_STATE, Native.networkChanged(phone))
            } finally {
                assertEquals(WS_OK, Native.phoneStop(phone))
            }
            val thrown = assertThrows(NativeException::class.java) { Native.phoneStop(start(sip.port, 2, events)) }
            assertEquals(WS_ERR_UNSUPPORTED, thrown.status)
            assertEquals(WS_ERR_INVALID_ARGUMENT, Native.networkChanged(0))
        }
    }
}
