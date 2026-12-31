package org.wisesip.expo

import org.wisesip.Account
import org.wisesip.Accounts
import org.wisesip.Call
import org.wisesip.CallEnd
import org.wisesip.CallEndKind
import org.wisesip.CallState
import org.wisesip.CallStats
import org.wisesip.Direction
import org.wisesip.Ice
import org.wisesip.IceServer
import org.wisesip.KeyExchange
import org.wisesip.MediaEncryption
import org.wisesip.MediaPath
import org.wisesip.MessageEvent
import org.wisesip.MessageFailure
import org.wisesip.MessageId
import org.wisesip.PhoneError
import org.wisesip.Registration
import org.wisesip.Transport

// What the TypeScript wrapper (src/phone.ts) expects, the same as ios/WiseSipExpoModule.swift sends: plain maps of strings, numbers,
// booleans and null; a field that is absent in Swift (an optional) is absent here too.

/** `user@domain`, the identity of an account. */
fun phoneId(account: Account): String = "${account.user}@${account.domain}"

/** The id of a call that is unique across the `Accounts`: Kotlin call ids are per phone, so it is `<PhoneId>/<core id>`. */
fun callId(phone: String, id: Long): String = "$phone/$id"

/** The phone id and core id a [callId] names; null when it is not of that shape. */
fun parseCallId(id: String): Pair<String, Long>? {
    val slash = id.lastIndexOf('/')
    if (slash < 0) return null
    val number = id.substring(slash + 1).toLongOrNull() ?: return null
    return id.substring(0, slash) to number
}

/** The code a refusal carries to JavaScript: the `PhoneError` case name in lower camel case. */
fun errorCode(error: PhoneError): String = error.name.replaceFirstChar { it.lowercaseChar() }

fun endKindName(kind: CallEndKind): String = kind.name.replaceFirstChar { it.lowercaseChar() }

fun modeName(mode: Accounts.Mode): String = mode.name.lowercase()

fun pathName(path: MediaPath): String = path.name.lowercase()

fun registrationPayload(phone: String, registration: Registration): Map<String, Any?> {
    val out = linkedMapOf<String, Any?>("phone" to phone)
    when (registration) {
        Registration.Registering -> out["kind"] = "registering"
        is Registration.Registered -> { out["kind"] = "registered"; out["expires"] = registration.expires }
        is Registration.Failed -> {
            out["kind"] = "failed"
            out["reason"] = registration.reason
            registration.status?.let { out["status"] = it }
        }
        is Registration.Lost -> { out["kind"] = "lost"; out["reason"] = registration.reason }
        Registration.Stopped -> out["kind"] = "stopped"
    }
    return out
}

fun endPayload(end: CallEnd): Map<String, Any?> {
    val out = linkedMapOf<String, Any?>("kind" to endKindName(end.kind), "reason" to end.reason, "report" to end.report)
    end.sipStatus?.let { out["sipStatus"] = it }
    return out
}

/** The snapshot of a call that every call event carries (`CallInfo` of the TypeScript interface). */
fun callInfo(phone: String, call: Call): Map<String, Any?> {
    val out = linkedMapOf<String, Any?>(
        "id" to callId(phone, call.id),
        "account" to phone,
        "direction" to if (call.direction == Direction.Incoming) "incoming" else "outgoing",
        "remote" to call.remote,
        "sipCallId" to call.sipCallId,
        "hasVideo" to call.hasVideo.value,
        "isOnHold" to call.isOnHold.value,
        "isRemoteOnHold" to call.isRemoteOnHold.value,
        "mode" to modeName(call.mode.value),
        "audioPath" to pathName(call.audioPath.value),
        "videoPath" to pathName(call.videoPath.value),
    )
    when (val state = call.state.value) {
        CallState.Calling -> out["state"] = "calling"
        CallState.Ringing -> out["state"] = "ringing"
        CallState.Incoming -> out["state"] = "incoming"
        CallState.Active -> out["state"] = "active"
        is CallState.Ended -> { out["state"] = "ended"; out["end"] = endPayload(state.end) }
    }
    return out
}

/** A counter as a JSON number: Int, clamped (a count of 2^31 or more does not happen in a call of a few hours). */
private fun count(value: Long): Int = value.coerceIn(0L, Int.MAX_VALUE.toLong()).toInt()

fun statsPayload(stats: CallStats): Map<String, Any?> = linkedMapOf(
    "hasVideo" to stats.hasVideo,
    "durationMs" to count(stats.durationMs),
    "audioRtpSent" to count(stats.audioRtpSent),
    "audioRtpReceived" to count(stats.audioRtpReceived),
    "audioRtpLost" to count(stats.audioRtpLost),
    "videoRtpSent" to count(stats.videoRtpSent),
    "videoRtpReceived" to count(stats.videoRtpReceived),
    "videoFramesEncoded" to count(stats.videoFramesEncoded),
    "videoFramesDecoded" to count(stats.videoFramesDecoded),
    "videoKeyframesSent" to count(stats.videoKeyframesSent),
    "videoPliSent" to count(stats.videoPliSent),
    "videoPliReceived" to count(stats.videoPliReceived),
    "videoBytesSent" to count(stats.videoBytesSent),
)

fun accountPayload(account: Account): Map<String, Any?> = linkedMapOf(
    "user" to account.user,
    "password" to account.password,
    "domain" to account.domain,
    "port" to account.port,
    "transport" to transportName(account.transport),
    "outboundProxy" to account.outboundProxy,
    "caFile" to account.caFile,
    "mediaEncryption" to account.mediaEncryption.name.lowercase(),
    "keyExchange" to account.keyExchange.name.lowercase(),
    "ice" to iceName(account.ice),
    "iceServers" to account.iceServers.map {
        linkedMapOf("kind" to iceServerKindName(it.kind), "host" to it.host, "port" to it.port, "user" to it.user, "password" to it.password)
    },
    "followsNetworkChanges" to account.followsNetworkChanges,
)

/** `off`, `on`, `relayOnly`. */
fun iceName(ice: Ice): String = ice.name.replaceFirstChar { it.lowercaseChar() }

/** `stun`, `turnUdp`, `turnTcp`, `turnTls`. */
fun iceServerKindName(kind: IceServer.Kind): String = kind.name.replaceFirstChar { it.lowercaseChar() }

/** The id of an end-to-end text, unique across the `Accounts` as a call's: `<PhoneId>/<core id>`. */
fun messageId(phone: String, id: MessageId): String = "$phone/${id.value}"

/**
 * The flat `onMessageEvent` of a phone's message event (`NativeMessageEvent` of the TypeScript interface). A received message that is
 * not UTF-8 text has an empty text; a failed save carries no cause (it may name a path).
 */
fun messagePayload(phone: String, event: MessageEvent): Map<String, Any?> {
    val out = linkedMapOf<String, Any?>("phone" to phone)
    when (event) {
        is MessageEvent.Received -> {
            out["kind"] = "received"; out["from"] = event.message.from; out["text"] = event.message.text ?: ""
            out["encrypted"] = event.message.isEncrypted
        }
        is MessageEvent.Delivered -> { out["kind"] = "delivered"; out["id"] = messageId(phone, event.id) }
        is MessageEvent.Trusted -> { out["kind"] = "trusted"; out["peer"] = event.peer; out["safetyNumber"] = event.safetyNumber }
        is MessageEvent.KeyChanged -> { out["kind"] = "keyChanged"; out["peer"] = event.peer; out["safetyNumber"] = event.safetyNumber }
        is MessageEvent.Undecryptable -> { out["kind"] = "undecryptable"; out["peer"] = event.peer }
        is MessageEvent.StateSaveFailed -> out["kind"] = "stateSaveFailed"
    }
    return out
}

/**
 * A send the server refused or that never went (`NativeSendFailure`): `sendText` resolves with it, because only a code and a message of
 * a rejection reach JavaScript. `status` is absent when the server gave none.
 */
fun sendFailurePayload(failure: MessageFailure): Map<String, Any?> {
    val out = linkedMapOf<String, Any?>("reason" to failure.reason)
    failure.status?.let { out["status"] = it }
    return mapOf("failure" to out)
}

fun transportName(transport: Transport): String = when (transport) {
    Transport.Udp -> "udp"
    Transport.Tcp -> "tcp"
    Transport.Tls -> "tls"
}

/**
 * An account from JavaScript: an unknown transport is UDP. [caFile] is kept over every transport, as a TURN server over TLS needs it too
 * (as on iOS). An unknown setting of encryption or ICE is refused ([PhoneRefused] `invalidArgument`): it must never become
 * a plain call, or a direct one, in silence.
 */
@Suppress("LongParameterList")
fun accountOf(
    user: String, password: String, domain: String, port: Int, transport: String, outboundProxy: String?, caFile: String? = null,
    mediaEncryption: String = "off", keyExchange: String = "sdes", ice: String = "off", iceServers: List<IceServer> = emptyList(),
    followsNetworkChanges: Boolean = false,
): Account {
    val mapped = when (transport) {
        "tls" -> Transport.Tls
        "tcp" -> Transport.Tcp
        else -> Transport.Udp
    }
    val encryption = MediaEncryption.entries.find { it.name.lowercase() == mediaEncryption } ?: throw PhoneRefused(PhoneError.InvalidArgument)
    val keys = KeyExchange.entries.find { it.name.lowercase() == keyExchange } ?: throw PhoneRefused(PhoneError.InvalidArgument)
    val way = Ice.entries.find { iceName(it) == ice } ?: throw PhoneRefused(PhoneError.InvalidArgument)
    return Account(
        user, password, domain, port.coerceIn(0, 65535), mapped, outboundProxy, caFile, encryption, keys, way, iceServers,
        followsNetworkChanges,
    )
}

/** A server from JavaScript; an unknown kind and a port that is none are refused ([PhoneRefused] `invalidArgument`). */
fun iceServerOf(kind: String, host: String, port: Int, user: String, password: String): IceServer {
    val known = IceServer.Kind.entries.find { iceServerKindName(it) == kind }
    if (known == null || port !in 0..65535) throw PhoneRefused(PhoneError.InvalidArgument)
    return IceServer(known, host, port, user, password)
}
