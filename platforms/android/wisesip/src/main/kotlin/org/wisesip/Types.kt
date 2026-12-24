package org.wisesip

import java.nio.ByteBuffer

/** How a phone reaches the registrar; [code] is the C ABI's `WS_TRANSPORT_*`. */
enum class Transport(internal val code: Int) {
    Udp(0),
    Tcp(1),

    /** SIP over TLS; the registrar's certificate is verified (see [Account.caFile]). */
    Tls(2),
}

/** Whether calls carry encrypted media (SRTP); [code] is the C ABI's `WS_MEDIA_ENCRYPTION_*`. */
enum class MediaEncryption(internal val code: Int) {
    /** Plain RTP; a call that takes only encrypted media is refused. */
    Off(0),

    /** Encrypted when the far end can, else plain. The server, or a proxy on the way, can make a call plain. */
    Optional(1),

    /** Encrypted, or no call. */
    Required(2),
}

/** How the keys of encrypted media are agreed; [code] is the C ABI's `WS_KEY_EXCHANGE_*`. */
enum class KeyExchange(internal val code: Int) {
    /** In the call's signalling (RFC 4568): the servers it passes can read them. */
    Sdes(0),

    /**
     * By a DTLS handshake between the two ends of the media (RFC 5764). This SDK has no ICE, so a server that sends its
     * handshake only to the address in the call description (Asterisk) does not reach a phone behind NAT.
     */
    Dtls(1),
}

enum class Direction { Outgoing, Incoming }

/**
 * Where a phone registers and as whom. [outboundProxy] ("host:port" or "host"), when set, is
 * where the phone sends its requests instead of resolving [domain]. [caFile], for [Transport.Tls]
 * only: the path of a PEM file with the certificate(s) of a CA to trust besides the system's roots
 * (a private CA); null for the system's roots alone. A file that cannot be read or holds no
 * certificate fails the registration, not the start. [mediaEncryption]: whether calls carry encrypted media; anything but
 * [MediaEncryption.Off] needs [Transport.Tls], and fails the registration without it. [keyExchange] counts only then.
 */
data class Account(
    val user: String,
    val password: String,
    val domain: String,
    val port: Int = 5060,
    val transport: Transport = Transport.Udp,
    val outboundProxy: String? = null,
    val caFile: String? = null,
    val mediaEncryption: MediaEncryption = MediaEncryption.Off,
    val keyExchange: KeyExchange = KeyExchange.Sdes,
) {
    /** Never prints the password. */
    override fun toString(): String =
        "Account(user=$user, domain=$domain, port=$port, transport=$transport, outboundProxy=$outboundProxy, caFile=$caFile, " +
            "mediaEncryption=$mediaEncryption, keyExchange=$keyExchange)"
}

/** Where the phone's audio and pictures come from. */
enum class MediaOptions {
    /** The SDK runs the microphone, speaker and camera. */
    Automatic,

    /** A 440 Hz tone and the synthetic camera: for tests and demos. */
    Synthetic,

    /** The app pushes audio and pictures ([Phone.pushAudio], [Phone.pushVideo]). */
    Custom,
}

/** The layout of a picture given to [Phone.pushVideo]; [code] is the C ABI's `WS_PIXEL_*`. */
enum class PixelFormat(internal val code: Int) {
    I420(1),
    Nv12(2),
    Nv21(3),
    Bgra(4),
    Rgba(5),
}

/** Why a command was refused: the names of the Core's command errors. */
enum class PhoneError {
    InvalidArgument,
    Stopped,
    NotRegistered,
    Busy,
    NoSuchCall,
    WrongState,
    Unsupported,
    InCallback,
    AbiMismatch,
    Merged,
    NotMerged,
    ;

    internal companion object {
        /** The error of a `WsStatus` other than `WS_OK`; a status this SDK does not know is [Unsupported]. */
        fun ofStatus(status: Int): PhoneError = when (status) {
            1 -> InvalidArgument
            2 -> Stopped
            3 -> NotRegistered
            4 -> Busy
            5 -> NoSuchCall
            6 -> WrongState
            8 -> InCallback
            9 -> Merged
            10 -> NotMerged
            else -> Unsupported
        }
    }
}

/** Why a call is over (`spec.md`, Names). */
enum class CallEndKind {
    LocalHangup,
    RemoteHangup,
    Declined,
    Busy,
    NotFound,
    Rejected,
    NoAnswer,
    Cancelled,
    Missed,
    LocalDeclined,
    Network,
    Media,
    InvalidTarget,
    MediaTimeout,
    SessionExpired,
    NoAck,
    RegistrationLost,
    PhoneStopped,
    ;

    internal companion object {
        /** The end of a `WS_END_*` number; a number this SDK does not know is [Network]. */
        fun ofCode(code: Int): CallEndKind = entries.getOrNull(code - 1) ?: Network
    }
}

/** How a call ended: [sipStatus] is the status that ended it, when there is one. */
data class CallEnd(
    val kind: CallEndKind,
    val sipStatus: Int?,
    val reason: String,
    val report: String,
)

sealed interface Registration {
    data object Registering : Registration
    data class Registered(val expires: Int) : Registration
    data class Failed(val status: Int?, val reason: String) : Registration
    data class Lost(val reason: String) : Registration
    data object Stopped : Registration
}

sealed interface CallState {
    data object Calling : CallState
    data object Ringing : CallState
    data object Incoming : CallState
    data object Active : CallState
    data class Ended(val end: CallEnd) : CallState
}

/** The counters of an answered call (`WsStats`). */
data class CallStats(
    val hasVideo: Boolean,
    val durationMs: Long,
    val audioRtpSent: Long,
    val audioRtpReceived: Long,
    val audioRtpLost: Long,
    val videoRtpSent: Long,
    val videoRtpReceived: Long,
    val videoFramesEncoded: Long,
    val videoFramesDecoded: Long,
    val videoKeyframesSent: Long,
    val videoPliSent: Long,
    val videoPliReceived: Long,
    val videoBytesSent: Long,
)

/** A command the Core refused. */
class PhoneException(val error: PhoneError) : Exception("The Core refused the command: $error")

/** [Call.awaitConnected] on a call that ended without being answered. */
class CallFailedException(val end: CallEnd) :
    Exception("The call ended before it was answered: ${end.kind} ${end.reason}".trim())

/** [Phone.register] when the registrar refuses the registration: the SIP [status] and the [reason] the Core gave. */
class RegistrationFailedException(val status: Int, val reason: String) : Exception("The registrar refused the registration: $status $reason")

/** The planes of a picture for [Phone.pushVideo] are direct buffers; this is what the Core takes. */
internal fun ByteBuffer.requireDirect(): ByteBuffer =
    if (isDirect) this else throw PhoneException(PhoneError.InvalidArgument)
