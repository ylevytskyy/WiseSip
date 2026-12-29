package org.wisesip.internal

import java.util.concurrent.CopyOnWriteArrayList
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

private data class Event(val change: Int, val iceStream: Int, val regState: Int, val end: Int)

private class Events : NativeListener {
    val seen = CopyOnWriteArrayList<Event>()

    override fun onEvent(
        kind: Int, change: Int, regState: Int, regStatus: Int, regExpires: Int, regReason: String,
        callId: Long, direction: Int, state: Int, video: Boolean, held: Boolean, remoteHeld: Boolean,
        answered: Boolean, end: Int, sipStatus: Int, remote: String, reason: String, report: String,
        sipCallId: String, messageId: Long, from: String, displayName: String?, contentType: String,
        body: ByteArray?, date: String?, messageStatus: Int, messageReason: String, safetyNumber: String?,
        iceStream: Int,
    ) {
        seen += Event(change, iceStream, regState, end)
    }

    override fun onAudio(callId: Long, samples: ShortArray, sampleRate: Int) = Unit
    override fun onVideo(callId: Long, frame: Long) = Unit

    fun awaitChange(change: Int, count: Int = 1): Event {
        await("change $change", { seen }) { seen.count { it.change == change } >= count }
        return seen.filter { it.change == change }[count - 1]
    }
}

/** One element for each server, as the library takes them. */
private class Servers(vararg servers: List<Any>) {
    val kinds = servers.map { it[0] as Int }.toIntArray()
    val hosts = servers.map { it[1] as String }.toTypedArray()
    val ports = servers.map { it[2] as Int }.toIntArray()
    val users = servers.map { it[3] as String }.toTypedArray()
    val passwords = servers.map { it[4] as String }.toTypedArray()
}

/** The ICE setting and its servers, down to what a phone sends for them. */
class IceTest {
    private companion object {
        const val WS_OK = 0
        const val WS_ERR_INVALID_ARGUMENT = 1
        const val WS_ERR_STOPPED = 2
        const val WS_ERR_UNSUPPORTED = 7
        const val WS_REG_REGISTERED = 2
        const val OFF = 0
        const val ON = 1
        const val RELAY_ONLY = 2
        const val STUN = 1
        const val TURN_UDP = 2
        const val CHANGE_ENDED = 9
        const val CHANGE_ICE_FAILED = 11
        const val STREAM_AUDIO = 1
    }

    private fun start(port: Int, ice: Int, servers: Servers, events: NativeListener = Events()): Long = Native.phoneStart(
        "7", "pw", "127.0.0.1", port, transport = 0, playbackRate = 48_000, outboundProxy = null, toneHz = 0, bridge = 0,
        messageTypes = null, caFile = null, e2eKey = null, e2eState = null, mediaEncryption = 0, keyExchange = 0,
        ice = ice, iceKinds = servers.kinds, iceHosts = servers.hosts, icePorts = servers.ports, iceUsers = servers.users,
        icePasswords = servers.passwords, networkChanges = 0, listener = events,
    )

    private fun replace(phone: Long, servers: Servers): Int =
        Native.setIceServers(phone, servers.kinds, servers.hosts, servers.ports, servers.users, servers.passwords)

    private fun turn(server: Udp, user: String, password: String) = listOf<Any>(TURN_UDP, "127.0.0.1", server.port, user, password)

    /** Runs [test] with a registered phone and stops it. */
    private fun withPhone(sip: SipServer, ice: Int, servers: Servers, test: (Long, Events) -> Unit) {
        val events = Events()
        val phone = start(sip.port, ice, servers, events)
        try {
            await("a registered phone") { events.seen.any { it.regState == WS_REG_REGISTERED } }
            test(phone, events)
        } finally {
            assertEquals(WS_OK, Native.phoneStop(phone))
        }
    }

    @Test
    fun aPhoneOffersIceAsItWasTold() {
        for ((ice, offered) in listOf(OFF to false, ON to true)) {
            SipServer().use { sip ->
                withPhone(sip, ice, Servers()) { phone, events ->
                    Native.dial(phone, "1003", false)
                    events.awaitChange(CHANGE_ENDED)
                    assertEquals("$ice: ${sip.offers}", offered, "a=ice-ufrag:" in sip.offers.first())
                }
            }
        }
    }

    @Test
    fun everyServerOfTheListIsAskedWithItsOwnUserAndPassword() {
        SipServer().use { sip ->
            Server("").use { stun ->
                Server("word-a").use { a ->
                    Server("word-b").use { b ->
                        // The first is nobody's address, so whoever asks at the host of another asks nobody.
                        val servers = Servers(
                            listOf(TURN_UDP, "192.0.2.1", 3478, "nobody", "word"),
                            listOf(STUN, "127.0.0.1", stun.port, "", ""), turn(a, "anna", "word-a"), turn(b, "ben", "word-b"),
                        )
                        withPhone(sip, ON, servers) { phone, events ->
                            Native.dial(phone, "1003", false)
                            events.awaitChange(CHANGE_ENDED)
                        }
                        assertTrue("${stun.asked}", Asked("binding", null) in stun.asked && stun.asked.none { it.method == "allocate" })
                        assertEquals(setOf("anna"), a.asked.filter { it.method == "allocate" }.map { it.user }.toSet())
                        assertEquals(setOf("ben"), b.asked.filter { it.method == "allocate" }.map { it.user }.toSet())
                    }
                }
            }
        }
    }

    @Test
    fun aNewListIsForTheCallsAfterIt() {
        SipServer().use { sip ->
            Server("new").use { server ->
                withPhone(sip, RELAY_ONLY, Servers(turn(server, "anna", "old"))) { phone, events ->
                    Native.dial(phone, "1003", false)
                    events.awaitChange(CHANGE_ENDED)
                    assertEquals(setOf(null), server.asked.map { it.user }.toSet())

                    assertEquals(WS_OK, replace(phone, Servers(turn(server, "ben", "new"))))
                    server.asked.clear()
                    Native.dial(phone, "1003", false)
                    events.awaitChange(CHANGE_ENDED, count = 2)
                    assertEquals(setOf("ben"), server.asked.map { it.user }.toSet())
                }
                // Without a relay a phone that may use nothing else calls nobody.
                assertEquals(emptyList<String>(), sip.offers.toList())
            }
        }
    }

    @Test
    fun aListThatCannotBeIsRefusedAndChangesNothing() {
        SipServer().use { sip ->
            Server("word").use { server ->
                val good = turn(server, "anna", "word")
                val uneven = Servers(good).let { all ->
                    listOf(
                        "hosts" to { phone: Long -> Native.setIceServers(phone, all.kinds, emptyArray(), all.ports, all.users, all.passwords) },
                        "ports" to { phone: Long -> Native.setIceServers(phone, all.kinds, all.hosts, IntArray(2), all.users, all.passwords) },
                        "users" to { phone: Long -> Native.setIceServers(phone, all.kinds, all.hosts, all.ports, emptyArray(), all.passwords) },
                        "passwords" to { phone: Long -> Native.setIceServers(phone, all.kinds, all.hosts, all.ports, all.users, emptyArray()) },
                        "kinds" to { phone: Long -> Native.setIceServers(phone, IntArray(0), all.hosts, all.ports, all.users, all.passwords) },
                    )
                }
                val bad = listOf(
                    listOf(TURN_UDP, "turn:h", 0, "u", "p") to WS_ERR_INVALID_ARGUMENT,
                    listOf(TURN_UDP, "h\u0000", 0, "u", "p") to WS_ERR_INVALID_ARGUMENT,
                    listOf(TURN_UDP, "h", 65_536, "u", "p") to WS_ERR_INVALID_ARGUMENT,
                    listOf(TURN_UDP, "h", -1, "u", "p") to WS_ERR_INVALID_ARGUMENT,
                    listOf(TURN_UDP, "h", 0, "", "p") to WS_ERR_INVALID_ARGUMENT,
                    listOf(9, "h", 0, "u", "p") to WS_ERR_UNSUPPORTED,
                )
                withPhone(sip, RELAY_ONLY, Servers(good)) { phone, events ->
                    for ((fields, status) in bad) {
                        assertEquals("$fields", status, replace(phone, Servers(fields)))
                        val thrown = assertThrows("$fields", NativeException::class.java) {
                            Native.phoneStop(start(sip.port, ON, Servers(fields)))
                        }
                        assertEquals("$fields", status, thrown.status)
                    }
                    for ((what, call) in uneven) assertEquals(what, WS_ERR_INVALID_ARGUMENT, call(phone))
                    Native.dial(phone, "1003", false)
                    events.awaitChange(CHANGE_ENDED)
                    assertEquals(setOf("anna"), server.asked.map { it.user }.toSet())
                }
            }
        }
    }

    @Test
    fun anUnknownSettingAndAPhoneThatIsNoneAreRefused() {
        val thrown = assertThrows(NativeException::class.java) { Native.phoneStop(start(5060, 3, Servers())) }
        assertEquals(WS_ERR_UNSUPPORTED, thrown.status)
        assertEquals(WS_ERR_INVALID_ARGUMENT, replace(0, Servers()))
        assertEquals(WS_ERR_STOPPED, replace(0x1000, Servers()))
    }

    /** It takes the 15 s that the Core gives a call to find its way. */
    @Test
    fun aWayThatIsNotFoundIsToldWithItsStream() {
        Udp { emptyList() }.use { silent ->
            SipServer(answerWithIce(silent.port)).use { sip ->
                withPhone(sip, ON, Servers()) { phone, events ->
                    Native.dial(phone, "1003", false)
                    assertEquals(STREAM_AUDIO, events.awaitChange(CHANGE_ICE_FAILED).iceStream)
                    assertTrue(events.seen.filter { it.change != CHANGE_ICE_FAILED }.all { it.iceStream == 0 })
                }
            }
        }
    }
}
