package org.wisesip.expo

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.wisesip.Account
import org.wisesip.Accounts
import org.wisesip.CallEnd
import org.wisesip.CallEndKind
import org.wisesip.CallStats
import org.wisesip.IncomingMessage
import org.wisesip.KeyExchange
import org.wisesip.MediaEncryption
import org.wisesip.MessageEvent
import org.wisesip.MessageFailure
import org.wisesip.MessageId
import org.wisesip.PhoneError
import org.wisesip.Registration
import org.wisesip.Transport

class MappingTest {
    @Test fun phoneId_is_user_at_domain() {
        assertEquals("1011@10.0.2.2", phoneId(Account("1011", "secret", "10.0.2.2", 5070)))
    }

    @Test fun call_id_is_phone_id_slash_core_id() {
        assertEquals("1011@10.0.2.2/7", callId("1011@10.0.2.2", 7))
    }

    @Test fun call_id_parses_back_to_phone_and_number() {
        assertEquals("1011@10.0.2.2" to 7L, parseCallId("1011@10.0.2.2/7"))
    }

    @Test fun call_id_without_a_slash_or_number_is_not_a_call() {
        assertNull(parseCallId("nonsense"))
        assertNull(parseCallId("1011@h/x"))
        assertNull(parseCallId("1011@h/"))
    }

    @Test fun refusal_codes_are_the_lower_camel_case_names_of_the_typescript_wrapper() {
        val expected = listOf(
            "invalidArgument", "stopped", "notRegistered", "busy", "noSuchCall", "wrongState",
            "unsupported", "inCallback", "abiMismatch", "merged", "notMerged",
        )
        assertEquals(expected, PhoneError.entries.map { errorCode(it) })
    }

    @Test fun every_end_kind_has_its_lower_camel_case_name() {
        val expected = listOf(
            "localHangup", "remoteHangup", "declined", "busy", "notFound", "rejected", "noAnswer", "cancelled", "missed",
            "localDeclined", "network", "media", "invalidTarget", "mediaTimeout", "sessionExpired", "noAck",
            "registrationLost", "phoneStopped",
        )
        assertEquals(expected, CallEndKind.entries.map { endKindName(it) })
    }

    @Test fun modes_are_lower_case() {
        assertEquals(listOf("idle", "held", "private", "merged"), Accounts.Mode.entries.map { modeName(it) })
    }

    @Test fun registered_carries_expires() {
        assertEquals(
            mapOf("phone" to "p", "kind" to "registered", "expires" to 300),
            registrationPayload("p", Registration.Registered(300)),
        )
    }

    @Test fun failed_carries_status_and_reason_and_omits_a_missing_status() {
        assertEquals(
            mapOf("phone" to "p", "kind" to "failed", "reason" to "Forbidden", "status" to 403),
            registrationPayload("p", Registration.Failed(403, "Forbidden")),
        )
        assertFalse(registrationPayload("p", Registration.Failed(null, "timeout")).containsKey("status"))
    }

    @Test fun lost_registering_and_stopped_have_their_kind() {
        assertEquals(mapOf("phone" to "p", "kind" to "lost", "reason" to "net"), registrationPayload("p", Registration.Lost("net")))
        assertEquals(mapOf("phone" to "p", "kind" to "registering"), registrationPayload("p", Registration.Registering))
        assertEquals(mapOf("phone" to "p", "kind" to "stopped"), registrationPayload("p", Registration.Stopped))
    }

    @Test fun an_end_without_a_sip_status_omits_it() {
        val end = CallEnd(CallEndKind.RemoteHangup, null, "bye", "report")
        assertEquals(mapOf("kind" to "remoteHangup", "reason" to "bye", "report" to "report"), endPayload(end))
        assertEquals(486, endPayload(CallEnd(CallEndKind.Busy, 486, "Busy Here", "")).get("sipStatus"))
    }

    @Test fun stats_are_plain_numbers_under_the_names_of_the_typescript_interface() {
        val stats = CallStats(true, 1500, 10, 20, 3, 4, 5, 6, 7, 8, 9, 10, 11)
        assertEquals(
            mapOf(
                "hasVideo" to true, "durationMs" to 1500, "audioRtpSent" to 10, "audioRtpReceived" to 20, "audioRtpLost" to 3,
                "videoRtpSent" to 4, "videoRtpReceived" to 5, "videoFramesEncoded" to 6, "videoFramesDecoded" to 7,
                "videoKeyframesSent" to 8, "videoPliSent" to 9, "videoPliReceived" to 10, "videoBytesSent" to 11,
            ),
            statsPayload(stats),
        )
    }

    @Test fun a_huge_counter_is_clamped_to_what_a_json_number_holds() {
        assertEquals(Int.MAX_VALUE, statsPayload(CallStats(false, Long.MAX_VALUE, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0))["durationMs"])
    }

    @Test fun an_account_is_listed_with_a_null_proxy_and_its_transport_name() {
        assertEquals(
            mapOf(
                "user" to "u", "password" to "pw", "domain" to "d", "port" to 5070, "transport" to "tcp", "outboundProxy" to null,
                "caFile" to null, "mediaEncryption" to "off", "keyExchange" to "sdes",
            ),
            accountPayload(Account("u", "pw", "d", 5070, Transport.Tcp, null)),
        )
        assertEquals("udp", accountPayload(Account("u", "pw", "d"))["transport"])
    }

    @Test fun an_account_comes_from_javascript_with_port_and_transport() {
        assertEquals(Account("u", "pw", "d", 5070, Transport.Tcp, "p:1"), accountOf("u", "pw", "d", 5070, "tcp", "p:1"))
        assertEquals(Transport.Udp, accountOf("u", "pw", "d", 5060, "anything", null).transport)
        assertTrue(accountOf("u", "pw", "d", 70000, "udp", null).port in 0..65535)
    }

    @Test fun a_tls_account_is_listed_as_tls_with_its_ca_file() {
        val listed = accountPayload(Account("u", "pw", "d", 5071, Transport.Tls, null, "/data/ca.pem"))
        assertEquals("tls", listed["transport"])
        assertEquals("/data/ca.pem", listed["caFile"])
    }

    @Test fun a_tls_account_comes_from_javascript_with_its_ca_file() {
        assertEquals(
            Account("u", "pw", "d", 5071, Transport.Tls, null, "/data/ca.pem"),
            accountOf("u", "pw", "d", 5071, "tls", null, "/data/ca.pem"),
        )
    }

    @Test fun a_ca_file_is_dropped_for_an_account_that_is_not_tls() {
        assertNull(accountOf("u", "pw", "d", 5060, "tcp", null, "/data/ca.pem").caFile)
        assertNull(accountOf("u", "pw", "d", 5060, "udp", null, "/data/ca.pem").caFile)
    }

    @Test fun the_encryption_settings_go_both_ways() {
        val encryptions = mapOf("off" to MediaEncryption.Off, "optional" to MediaEncryption.Optional, "required" to MediaEncryption.Required)
        val exchanges = mapOf("sdes" to KeyExchange.Sdes, "dtls" to KeyExchange.Dtls)
        for ((name, encryption) in encryptions) {
            for ((keys, exchange) in exchanges) {
                val account = Account("u", "pw", "d", 5071, Transport.Tls, mediaEncryption = encryption, keyExchange = exchange)
                assertEquals(account, accountOf("u", "pw", "d", 5071, "tls", null, null, name, keys))
                val listed = accountPayload(account)
                assertEquals(name to keys, listed["mediaEncryption"] to listed["keyExchange"])
            }
        }
    }

    @Test fun an_account_that_names_no_encryption_is_off_with_sdes() {
        val account = AccountRecord().account()
        assertEquals(MediaEncryption.Off to KeyExchange.Sdes, account.mediaEncryption to account.keyExchange)
    }

    /** The Core then fails the registration with the reason; dropped here, the calls would be plain in silence. */
    @Test fun encryption_stays_on_an_account_that_is_not_tls() {
        for (transport in listOf("udp", "tcp")) {
            assertEquals(MediaEncryption.Required, accountOf("u", "pw", "d", 5060, transport, null, null, "required", "dtls").mediaEncryption)
        }
    }

    @Test fun an_unknown_encryption_setting_is_refused_and_never_off() {
        for ((encryption, keys) in listOf("Required" to "sdes", "" to "sdes", "required" to "zrtp", "off" to "")) {
            val refused = assertThrows(PhoneRefused::class.java) { accountOf("u", "pw", "d", 5071, "tls", null, null, encryption, keys) }
            assertEquals("invalidArgument", refused.code)
        }
    }

    @Test fun message_id_is_phone_id_slash_core_id() {
        assertEquals("1221@10.0.2.2/12", messageId("1221@10.0.2.2", MessageId(12)))
    }

    private fun received(encrypted: Boolean, contentType: String, body: ByteArray) =
        MessageEvent.Received(IncomingMessage("1222@10.0.2.2", null, contentType, body, null, encrypted))

    @Test fun a_received_text_carries_sender_text_and_whether_it_was_encrypted() {
        assertEquals(
            mapOf("phone" to "p", "kind" to "received", "from" to "1222@10.0.2.2", "text" to "Привіт 👋", "encrypted" to true),
            messagePayload("p", received(true, "text/plain", "Привіт 👋".toByteArray())),
        )
        assertEquals(false, messagePayload("p", received(false, "text/plain; charset=UTF-8", "hi".toByteArray()))["encrypted"])
    }

    @Test fun a_received_message_that_is_not_text_has_an_empty_text() {
        assertEquals("", messagePayload("p", received(false, "application/octet-stream", byteArrayOf(1, 2)))["text"])
    }

    @Test fun delivered_names_the_message_id_of_the_phone() {
        assertEquals(mapOf("phone" to "p", "kind" to "delivered", "id" to "p/7"), messagePayload("p", MessageEvent.Delivered(MessageId(7))))
    }

    @Test fun trusted_and_key_changed_carry_peer_and_safety_number() {
        assertEquals(
            mapOf("phone" to "p", "kind" to "trusted", "peer" to "1222", "safetyNumber" to "12345"),
            messagePayload("p", MessageEvent.Trusted("1222", "12345")),
        )
        assertEquals(
            mapOf("phone" to "p", "kind" to "keyChanged", "peer" to "1222", "safetyNumber" to "67890"),
            messagePayload("p", MessageEvent.KeyChanged("1222", "67890")),
        )
    }

    @Test fun undecryptable_carries_the_peer() {
        assertEquals(mapOf("phone" to "p", "kind" to "undecryptable", "peer" to "1222"), messagePayload("p", MessageEvent.Undecryptable("1222")))
    }

    @Test fun state_save_failed_carries_only_its_kind_and_never_the_cause() {
        assertEquals(
            mapOf("phone" to "p", "kind" to "stateSaveFailed"),
            messagePayload("p", MessageEvent.StateSaveFailed(IllegalStateException("disk full"))),
        )
    }

    @Test fun a_refused_send_resolves_reason_and_status() {
        assertEquals(
            mapOf("failure" to mapOf("reason" to "Not Found", "status" to 404)),
            sendFailurePayload(MessageFailure(MessageId(3), 404, "Not Found")),
        )
    }

    @Test fun a_send_failure_without_a_status_omits_it() {
        assertEquals(mapOf("failure" to mapOf("reason" to "timeout")), sendFailurePayload(MessageFailure(MessageId(3), null, "timeout")))
    }
}
