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
import org.junit.Assert.fail

private const val WAIT_MS = 30_000L
private const val REALM = "test"

internal fun await(what: String, seen: () -> Any = { "" }, condition: () -> Boolean) {
    val deadline = System.nanoTime() + WAIT_MS * 1_000_000
    while (!condition()) {
        if (System.nanoTime() > deadline) fail("no $what within $WAIT_MS ms: ${seen()}")
        Thread.sleep(10)
    }
}

/** A UDP socket on the loopback interface; what [answer] makes of a packet goes back to its sender. */
internal open class Udp(private val answer: (ByteArray) -> List<ByteArray>) : Closeable {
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
internal data class Asked(val method: String, val user: String?)

/**
 * A STUN and TURN server that looks whether the password of a request is [password]. It relays nothing; with [grants] it
 * gives whoever has the right one the address [RELAYED], else it refuses all the same.
 */
internal class Server(
    private val password: String,
    private val grants: Boolean = false,
    val asked: CopyOnWriteArrayList<Asked> = CopyOnWriteArrayList(),
) : Udp({ packet -> listOfNotNull(answerOf(packet, password, grants, asked)) }) {

    /** The users that asked for an address with the right password; null stands for a wrong one. */
    val users: Set<String?> get() = asked.filter { it.method == "allocate" }.map { it.user }.toSet()

    companion object {
        /** Nothing is there. */
        const val RELAYED = "192.0.2.77 50000"

        private fun attribute(type: Int, value: ByteArray): ByteArray =
            ByteBuffer.allocate(4 + (value.size + 3) / 4 * 4).putShort(type.toShort()).putShort(value.size.toShort()).put(value).array()

        /** An IPv4 address as the XOR- attributes have it. */
        private fun hidden(address: List<Int>, port: Int): ByteArray =
            ByteBuffer.allocate(8).putShort(1).putShort((port xor 0x2112).toShort())
                .put(address.zip(listOf(0x21, 0x12, 0xA4, 0x42)) { a, b -> (a xor b).toByte() }.toByteArray()).array()

        /** RFC 8489 14.5: over all of [message] before the attribute, with a length that ends behind it. */
        private fun signature(message: ByteArray, user: String, password: String): ByteArray {
            val key = MessageDigest.getInstance("MD5").digest("$user:$REALM:$password".toByteArray())
            val signed = message.copyOf().also { ByteBuffer.wrap(it).putShort(2, (it.size + 24 - 20).toShort()) }
            return Mac.getInstance("HmacSHA1").apply { init(SecretKeySpec(key, "HmacSHA1")) }.doFinal(signed)
        }

        private fun answerOf(packet: ByteArray, password: String, grants: Boolean, asked: MutableList<Asked>): ByteArray? {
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
                    val right = signature(packet.copyOf(at), user, password).contentEquals(value)
                    asked += Asked("allocate", user.takeIf { right })
                    return if (right && grants) grant(packet, user, password) else refusal(packet, 403)
                }
                at += 4 + (length + 3) / 4 * 4
            }
            return refusal(packet, 401)
        }

        /** The relayed address, the caller's own (made up) and the lifetime. */
        private fun grant(request: ByteArray, user: String, password: String): ByteArray {
            val body = attribute(0x0016, hidden(listOf(192, 0, 2, 77), 50_000)) +
                attribute(0x0020, hidden(listOf(198, 51, 100, 7), 40_000)) + attribute(0x000D, byteArrayOf(0, 0, 2, 0x58))
            val unsigned = message(0x0103, request, body)
            return message(0x0103, request, body + attribute(0x0008, signature(unsigned, user, password)))
        }

        private fun refusal(request: ByteArray, code: Int): ByteArray {
            val body = attribute(0x0009, byteArrayOf(0, 0, (code / 100).toByte(), (code % 100).toByte())) +
                attribute(0x0014, REALM.toByteArray()) + attribute(0x0015, "nonce".toByteArray())
            return message(0x0113, request, body)
        }

        private fun message(type: Int, request: ByteArray, body: ByteArray): ByteArray =
            ByteBuffer.allocate(20 + body.size).putShort(type.toShort()).putShort(body.size.toShort())
                .put(request, 4, 16).put(body).array()
    }
}

/** The SIP server of one phone: it registers the phone and answers its calls with [answer], or refuses them with 486. */
internal class SipServer(
    private val answer: String? = null,
    val offers: CopyOnWriteArrayList<String> = CopyOnWriteArrayList(),
    /** The Contact of every REGISTER. */
    val contacts: CopyOnWriteArrayList<String> = CopyOnWriteArrayList(),
) : Udp({ packet -> listOfNotNull(replyTo(String(packet), answer, offers, contacts)?.toByteArray()) }) {
    private companion object {
        fun replyTo(request: String, answer: String?, offers: MutableList<String>, contacts: MutableList<String>): String? {
            val lines = request.substringBefore("\r\n\r\n").split("\r\n")
            val method = lines[0].substringBefore(' ')
            if (method == "ACK" || method == "SIP/2.0" || method.isBlank()) return null
            fun of(name: String) = lines.filter { it.startsWith("$name:", ignoreCase = true) }
            if (method == "REGISTER") contacts += of("Contact")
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

/** The answer of a far end with ICE and one address, `127.0.0.1:[port]`. */
internal fun answerWithIce(port: Int): String = listOf(
    "v=0", "o=- 1 1 IN IP4 127.0.0.1", "s=-", "c=IN IP4 127.0.0.1", "t=0 0", "a=ice-ufrag:farr",
    "a=ice-pwd:farawayfarawayfaraway1234", "m=audio $port RTP/AVP 0", "a=rtcp-mux", "a=sendrecv",
    "a=candidate:1 1 UDP 2130706431 127.0.0.1 $port typ host",
).joinToString("\r\n", postfix = "\r\n")
