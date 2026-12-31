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
     * By a DTLS handshake between the two ends of the media (RFC 5764). A server that sends its handshake only to the
     * address in the call description (Asterisk) reaches a phone behind NAT only with [Account.ice].
     */
    Dtls(1),
}

/** Whether calls look for a way through routers (ICE, RFC 8445); [code] is the C ABI's `WS_ICE_*`. */
enum class Ice(internal val code: Int) {
    /** Media goes to the address in the far end's call description. */
    Off(0),

    /**
     * The best way that works: direct, through routers, else by a TURN server. A far end without ICE is called as with
     * [Off], but with the public address that a server told, if any.
     */
    On(1),

    /**
     * By a TURN server only: the call description and the media show the far end no address of the phone (SIP's own
     * headers still have it). Without a relay there is no call: it ends with [CallEndKind.Media].
     */
    RelayOnly(2),
}

/**
 * A STUN or TURN server. [host]: an address (IPv6 without brackets) or a name; no port, no "turn:". [port] 0: 3478, or
 * 5349 for [Kind.TurnTls]. [user] and [password]: for TURN only, which needs both. No event, no error and no printed text
 * has the password.
 */
data class IceServer(
    val kind: Kind,
    val host: String,
    val port: Int = 0,
    val user: String = "",
    val password: String = "",
) {
    /** What a server is and how it is reached; [code] is the C ABI's `WS_ICE_SERVER_*`. */
    enum class Kind(internal val code: Int) {
        /** Tells the phone its public address, over UDP. */
        Stun(1),

        /** Relays media; reached over UDP. Without a [Stun] it tells the public address too. */
        TurnUdp(2),

        /** Relays media; reached over TCP, for networks that block UDP. */
        TurnTcp(3),

        /** Relays media; reached over TLS. The server's certificate is verified, as the registrar's is. */
        TurnTls(4),
    }

    /** Never prints the password. */
    override fun toString(): String = "IceServer(kind=$kind, host=$host, port=$port, user=$user)"
}

/** The way of a call's audio or video, for an account with ICE. */
enum class MediaPath {
    /** Nothing is known to be wrong: there is a way, it is still looked for, or the call goes without ICE. */
    Normal,

    /**
     * The far end has not answered for 15 s: what is sent may be lost. After 30 s without an answer the phone stops sending
     * the stream for good; a call none of whose streams has a way then ends with [CallEndKind.MediaTimeout].
     */
    Interrupted,

    /**
     * No way was found in 15 s. The phone looks for about 25 s more, but a call in which nothing is heard ends with
     * [CallEndKind.MediaTimeout] 30 s after the answer.
     */
    Failed,
}

enum class Direction { Outgoing, Incoming }

/**
 * Where a phone registers and as whom. [outboundProxy] ("host:port" or "host"), when set, is
 * where the phone sends its requests instead of resolving [domain]. [caFile], for [Transport.Tls]
 * and for an [IceServer.Kind.TurnTls] server: the path of a PEM file with the certificate(s) of private CAs, trusted
 * besides those that Android came with. A server with a public certificate needs none; a CA that the owner of the phone
 * has added is not trusted without it. A file that cannot be read or holds no certificate fails the registration of a phone that needs it, not the start.
 * [mediaEncryption]: whether calls carry encrypted media; anything but
 * [MediaEncryption.Off] needs [Transport.Tls], and fails the registration without it. [keyExchange] counts only then.
 * [ice]: whether calls look for a way through routers; it works over every transport and with every encryption.
 * [iceServers]: the STUN and TURN servers the phone asks when a call begins; no effect with [Ice.Off]. At most one is a
 * [IceServer.Kind.Stun]. Of the TURN servers the first that gives a relay has the call; those over UDP are asked first.
 * [Phone.setIceServers] replaces them while the phone runs. A server that cannot be makes the start throw.
 * [followsNetworkChanges]: whether a call goes on when the device changes its network, as from Wi-Fi to mobile data. The
 * phone then watches the networks of the device, registers anew from each new one and moves its calls there; without any
 * network it waits up to 30 s for one. It needs a [android.content.Context]: a [Phone] or an [Accounts] made without one
 * throws. With false a phone whose connection is lost stops, and its calls end.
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
    val ice: Ice = Ice.Off,
    val iceServers: List<IceServer> = emptyList(),
    val followsNetworkChanges: Boolean = false,
) {
    /** Never prints the password, nor that of a server. */
    override fun toString(): String =
        "Account(user=$user, domain=$domain, port=$port, transport=$transport, outboundProxy=$outboundProxy, caFile=$caFile, " +
            "mediaEncryption=$mediaEncryption, keyExchange=$keyExchange, ice=$ice, iceServers=$iceServers, " +
            "followsNetworkChanges=$followsNetworkChanges)"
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
