package org.wisesip.internal

import java.io.Closeable
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.InetAddress
import java.nio.ByteBuffer
import java.security.MessageDigest
import java.util.concurrent.CopyOnWriteArrayList
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec
import kotlin.concurrent.thread
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

private const val WAIT_MS = 30_000L
private const val REALM = "test"

private fun await(what: String, seen: () -> Any = { "" }, condition: () -> Boolean) {
    val deadline = System.nanoTime() + WAIT_MS * 1_000_000
    while (!condition()) {
        if (System.nanoTime() > deadline) fail("no $what within $WAIT_MS ms: ${seen()}")
        Thread.sleep(10)
    }
}

/** A UDP socket on the loopback interface; what [answer] makes of a packet goes back to its sender. */
private open class Udp(private val answer: (ByteArray) -> List<ByteArray>) : Closeable {
    private val socket = DatagramSocket(0, InetAddress.getLoopbackAddress())
    val port: Int = socket.localPort

    init {
        thread(isDaemon = true, name = "udp-$port") {
            val packet = DatagramPacket(ByteArray(4_096), 4_096)
            try {
                while (true) {
                    packet.length = 4_096
                    socket.receive(packet)
                    for (bytes in answer(packet.data.copyOf(packet.length))) {
                        socket.send(DatagramPacket(bytes, bytes.size, packet.socketAddress))
                    }
                }
            } catch (_: java.net.SocketException) {
                // closed
            }
        }
    }

    override fun close() = socket.close()
}

/** What a STUN or TURN server was asked: the method, and the user of a request that had the right password. */
private data class Asked(val method: String, val user: String?)

/** A STUN and TURN server that gives nothing, but looks whether the password of a request is [password]. */
private class Server(private val password: String, val asked: CopyOnWriteArrayList<Asked> = CopyOnWriteArrayList()) :
    Udp({ packet -> listOfNotNull(answerOf(packet, password, asked)) }) {

    private companion object {
        fun attribute(type: Int, value: ByteArray): ByteArray =
            ByteBuffer.allocate(4 + (value.size + 3) / 4 * 4).putShort(type.toShort()).putShort(value.size.toShort()).put(value).array()

        fun answerOf(packet: ByteArray, password: String, asked: MutableList<Asked>): ByteArray? {
            val type = ByteBuffer.wrap(packet).short.toInt()
            if (type == 0x0001) {
                asked += Asked("binding", null)
                return null
            }
            if (type != 0x0003) return null
            var user = ""
            var at = 20
            while (at + 4 <= packet.size) {
                val kind = ByteBuffer.wrap(packet, at, 2).short.toInt()
                val length = ByteBuffer.wrap(packet, at + 2, 2).short.toInt()
                val value = packet.copyOfRange(at + 4, at + 4 + length)
                if (kind == 0x0006) user = String(value)
                if (kind == 0x0008) {
                    // RFC 8489 14.5: over all before it, with a length that ends behind it.
                    val key = MessageDigest.getInstance("MD5").digest("$user:$REALM:$password".toByteArray())
                    val signed = packet.copyOf(at).also { ByteBuffer.wrap(it).putShort(2, (at + 24 - 20).toShort()) }
                    val mac = Mac.getInstance("HmacSHA1").apply { init(SecretKeySpec(key, "HmacSHA1")) }.doFinal(signed)
                    asked += Asked("allocate", user.takeIf { mac.contentEquals(value) })
                    return refusal(packet, 403)
                }
                at += 4 + (length + 3) / 4 * 4
            }
            return refusal(packet, 401)
        }

        fun refusal(request: ByteArray, code: Int): ByteArray {
            val body = attribute(0x0009, byteArrayOf(0, 0, (code / 100).toByte(), (code % 100).toByte())) +
                attribute(0x0014, REALM.toByteArray()) + attribute(0x0015, "nonce".toByteArray())
            return ByteBuffer.allocate(20 + body.size).putShort(0x0113).putShort(body.size.toShort())
                .put(request, 4, 16).put(body).array()
        }
    }
}

/** The SIP server of one phone: it registers the phone and answers its calls with [answer], or refuses them with 486. */
private class SipServer(
    private val answer: String? = null,
    val offers: CopyOnWriteArrayList<String> = CopyOnWriteArrayList(),
) : Udp({ packet -> listOfNotNull(replyTo(String(packet), answer, offers)?.toByteArray()) }) {
    private companion object {
        fun replyTo(request: String, answer: String?, offers: MutableList<String>): String? {
            val lines = request.substringBefore("\r\n\r\n").split("\r\n")
            val method = lines[0].substringBefore(' ')
            if (method == "ACK" || method == "SIP/2.0" || method.isBlank()) return null
            fun of(name: String) = lines.filter { it.startsWith("$name:", ignoreCase = true) }
            var body = ""
            var status = "200 OK"
            if (method == "INVITE") {
                offers += request.substringAfter("\r\n\r\n")
                if (answer == null) status = "486 Busy Here" else body = answer
            }
            val head = mutableListOf("SIP/2.0 $status")
            head += of("Via") + of("From") + of("To").map { if (";tag=" in it) it else "$it;tag=far" }
            head += of("Call-ID") + of("CSeq") + "Expires: 600"
            head += if (method == "INVITE") listOf("Contact: <${lines[0].split(' ')[1]}>") else of("Contact")
            if (body.isNotEmpty()) head += "Content-Type: application/sdp"
            head += "Content-Length: ${body.length}"
            return head.joinToString("\r\n", postfix = "\r\n\r\n") + body
        }
    }
}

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
        icePasswords = servers.passwords, listener = events,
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
            val answer = listOf(
                "v=0", "o=- 1 1 IN IP4 127.0.0.1", "s=-", "c=IN IP4 127.0.0.1", "t=0 0", "a=ice-ufrag:farr",
                "a=ice-pwd:farawayfarawayfaraway1234", "m=audio ${silent.port} RTP/AVP 0", "a=rtcp-mux", "a=sendrecv",
                "a=candidate:1 1 UDP 2130706431 127.0.0.1 ${silent.port} typ host",
            ).joinToString("\r\n", postfix = "\r\n")
            SipServer(answer).use { sip ->
                withPhone(sip, ON, Servers()) { phone, events ->
                    Native.dial(phone, "1003", false)
                    assertEquals(STREAM_AUDIO, events.awaitChange(CHANGE_ICE_FAILED).iceStream)
                    assertTrue(events.seen.filter { it.change != CHANGE_ICE_FAILED }.all { it.iceStream == 0 })
                }
            }
        }
    }
}
