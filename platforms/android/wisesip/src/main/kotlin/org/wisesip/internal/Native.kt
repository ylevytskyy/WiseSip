package org.wisesip.internal

import java.nio.ByteBuffer

/** A refusal of the Core: [status] is the `WsStatus` of the C ABI. */
internal class NativeException(val status: Int) :
    RuntimeException("status $status")

/**
 * Runs every probe, and throws an [UnsatisfiedLinkError] that names all the functions the loaded library lacks, if any.
 */
internal fun requireLinked(probes: Map<String, () -> Unit>) {
    val missing = probes.filterValues { probe ->
        try {
            probe()
            false
        } catch (_: NativeException) {
            false // linked: the refusal is what the probe asks for
        } catch (_: UnsatisfiedLinkError) {
            true
        }
    }.keys
    if (missing.isNotEmpty()) {
        throw UnsatisfiedLinkError(
            "libwisesip_jni is not of the same release as the WiseSip SDK: it lacks ${missing.joinToString()}. " +
                "Ship the library that comes with this version of the SDK.",
        )
    }
}

/**
 * The C ABI of the Core, one function for one (`libwisesip_jni`, crate `wisesip-jni`). A phone and
 * a frame are the pointers of the C ABI as `Long`; every command answers the `WsStatus` as `Int`.
 */
internal object Native {
    init {
        System.loadLibrary("wisesip_jni")
        requireLinked(probes())
    }

    /**
     * Each native function, by name, called with arguments that the library refuses before it reaches a phone, a
     * Bridge or a frame. A function is linked at its first call only, and `ws_abi_version` is the same for a library
     * that lacks the newer ones; so this is how one that is missing is found when the SDK loads.
     */
    internal fun probes(): Map<String, () -> Unit> {
        val none = ByteBuffer.allocateDirect(1)
        return mapOf(
            "abiVersion" to { abiVersion() },
            "phoneStart" to {
                phoneStart(
                    "", "", "", -1, 0, 0, null, 0, 0L, null, null, null, null, 0, 0,
                    0, IntArray(0), emptyArray(), IntArray(0), emptyArray(), emptyArray(), 0, Nobody,
                )
            },
            "phoneStop" to { phoneStop(0L) },
            "bridgeStart" to { bridgeStart(-1, 0, Nobody) },
            "bridgeStop" to { bridgeStop(0L) },
            "bridgePushAudio" to { bridgePushAudio(0L, ShortArray(0), -1, 0, 0) },
            "bridgeFocusCall" to { bridgeFocusCall(0L, 0L, 0L) },
            "bridgeSplitCall" to { bridgeSplitCall(0L, 0L, 0L) },
            "bridgeHoldCall" to { bridgeHoldCall(0L, 0L, 0L) },
            "bridgeMergeCalls" to { bridgeMergeCalls(0L, LongArray(0), LongArray(0)) },
            "dial" to { dial(0L, "", false) },
            "sendMessage" to { sendMessage(0L, "", "", ByteArray(0)) },
            "e2eSendText" to { e2eSendText(0L, "", "") },
            "e2eAcceptIdentity" to { e2eAcceptIdentity(0L, "", "") },
            "e2eRejectIdentity" to { e2eRejectIdentity(0L, "", "") },
            "e2eSafetyNumber" to { e2eSafetyNumber(0L, "") },
            "e2eExport" to { e2eExport(0L) },
            "answer" to { answer(0L, 0L, false) },
            "decline" to { decline(0L, 0L) },
            "hangUp" to { hangUp(0L, 0L) },
            "hold" to { hold(0L, 0L) },
            "resume" to { resume(0L, 0L) },
            "sendDtmf" to { sendDtmf(0L, 0L, "") },
            "setMuted" to { setMuted(0L, false) },
            "setCameraEnabled" to { setCameraEnabled(0L, false) },
            "setInputs" to { setInputs(0L, 0, 0) },
            "networkChanged" to { networkChanged(0L) },
            "setIceServers" to { setIceServers(0L, IntArray(0), emptyArray(), IntArray(0), emptyArray(), emptyArray()) },
            "stats" to { stats(0L, 0L) },
            "pushAudio" to { pushAudio(0L, ShortArray(0), -1, 0, 0) },
            "pushVideo" to { pushVideo(0L, 0, -1, 0, 0, none, 0, null, 0, null, 0) },
            "frameRetain" to { frameRetain(0L) },
            "frameRelease" to { frameRelease(0L) },
            "frameWidth" to { frameWidth(0L) },
            "frameHeight" to { frameHeight(0L) },
            "frameCopy" to { frameCopy(0L, 0, none, -1) },
            "statusText" to { statusText(0) },
        )
    }

    /** For [probes]: the starts are refused before they look at it. */
    private object Nobody : NativeListener, NativeBridgeListener {
        override fun onEvent(
            kind: Int, change: Int, regState: Int, regStatus: Int, regExpires: Int, regReason: String,
            callId: Long, direction: Int, state: Int, video: Boolean, held: Boolean, remoteHeld: Boolean,
            answered: Boolean, end: Int, sipStatus: Int, remote: String, reason: String, report: String,
            sipCallId: String, messageId: Long, from: String, displayName: String?, contentType: String,
            body: ByteArray?, date: String?, messageStatus: Int, messageReason: String, safetyNumber: String?,
            iceStream: Int,
        ) = Unit

        override fun onAudio(callId: Long, samples: ShortArray, sampleRate: Int) = Unit
        override fun onVideo(callId: Long, frame: Long) = Unit
        override fun onAudio(samples: ShortArray, sampleRate: Int) = Unit
        override fun onMode(phone: Long, mode: Int) = Unit
    }

    external fun abiVersion(): Int

    /**
     * Starts a phone; throws [NativeException] when the Core refuses. [playbackRate]: 8000, 16000 or 48000. [outboundProxy]: "host:port" or "host", null for none. [toneHz] non-zero: the phone's microphone is that tone. [bridge]: 0 for none, else a live [bridgeStart] handle (any other is refused with `WS_ERR_INVALID_ARGUMENT`).
     * [messageTypes]: the Content-Types of the messages the phone accepts, comma-separated; null or "" is "text/plain".
     * [caFile]: for TLS, the path of a PEM file of the CAs to trust; null or "" for none, as Android's own roots are not found.
     * [e2eKey]: 32 bytes for end-to-end text, null for none (then [e2eState] is ignored); [e2eState]: a blob [e2eExport]
     * or an `E2E_STATE_CHANGED` event gave, null for a new identity. Another key length, or an empty state, is refused
     * with `WS_ERR_INVALID_ARGUMENT`, as is a state the Core cannot open with the key.
     * [mediaEncryption]: 0 off, 1 optional, 2 required; [keyExchange]: 0 SDES, 1 DTLS. Any other value is refused with
     * `WS_ERR_UNSUPPORTED`; encryption without TLS fails the registration.
     * [ice]: 0 off, 1 on, 2 by a relay only; any other value is refused with `WS_ERR_UNSUPPORTED`. The servers for it
     * are arrays of one length, one element of each for a server: its kind (1 STUN, 2 TURN over UDP, 3 over TCP, 4 over
     * TLS), host, port (0 for the usual one), and the user name and password of a TURN server ("" for STUN). A server
     * that cannot be, or arrays of different lengths, are refused with `WS_ERR_INVALID_ARGUMENT`; an unknown kind, and
     * a second STUN server, with `WS_ERR_UNSUPPORTED`.
     * [networkChanges]: 0, the phone stops when it loses its connection; 1, it waits for [networkChanged] and goes on.
     * Any other value is refused with `WS_ERR_UNSUPPORTED`.
     */
    @Suppress("LongParameterList")
    external fun phoneStart(
        user: String,
        password: String,
        domain: String,
        port: Int,
        transport: Int,
        playbackRate: Int,
        outboundProxy: String?,
        toneHz: Int,
        bridge: Long,
        messageTypes: String?,
        caFile: String?,
        e2eKey: ByteArray?,
        e2eState: ByteArray?,
        mediaEncryption: Int,
        keyExchange: Int,
        ice: Int,
        iceKinds: IntArray,
        iceHosts: Array<String>,
        icePorts: IntArray,
        iceUsers: Array<String>,
        icePasswords: Array<String>,
        networkChanges: Int,
        listener: NativeListener,
    ): Long

    /** A phone without ICE that does not follow the device to another network. */
    @Suppress("LongParameterList")
    fun phoneStart(
        user: String,
        password: String,
        domain: String,
        port: Int,
        transport: Int,
        playbackRate: Int,
        outboundProxy: String?,
        toneHz: Int,
        bridge: Long,
        messageTypes: String?,
        caFile: String?,
        e2eKey: ByteArray?,
        e2eState: ByteArray?,
        mediaEncryption: Int,
        keyExchange: Int,
        listener: NativeListener,
    ): Long = phoneStart(
        user, password, domain, port, transport, playbackRate, outboundProxy, toneHz, bridge, messageTypes, caFile,
        e2eKey, e2eState, mediaEncryption, keyExchange,
        0, IntArray(0), emptyArray(), IntArray(0), emptyArray(), emptyArray(), 0, listener,
    )

    /** A phone without media encryption. */
    @Suppress("LongParameterList")
    fun phoneStart(
        user: String,
        password: String,
        domain: String,
        port: Int,
        transport: Int,
        playbackRate: Int,
        outboundProxy: String?,
        toneHz: Int,
        bridge: Long,
        messageTypes: String?,
        caFile: String?,
        e2eKey: ByteArray?,
        e2eState: ByteArray?,
        listener: NativeListener,
    ): Long = phoneStart(
        user, password, domain, port, transport, playbackRate, outboundProxy, toneHz, bridge, messageTypes, caFile,
        e2eKey, e2eState, 0, 0, listener,
    )

    /** A phone without end-to-end text. */
    @Suppress("LongParameterList")
    fun phoneStart(
        user: String,
        password: String,
        domain: String,
        port: Int,
        transport: Int,
        playbackRate: Int,
        outboundProxy: String?,
        toneHz: Int,
        bridge: Long,
        messageTypes: String?,
        caFile: String?,
        listener: NativeListener,
    ): Long = phoneStart(
        user, password, domain, port, transport, playbackRate, outboundProxy, toneHz, bridge, messageTypes, caFile,
        null, null, listener,
    )

    /** A phone of no bridge and no tone, as before the Bridge existed. */
    fun phoneStart(
        user: String,
        password: String,
        domain: String,
        port: Int,
        transport: Int,
        playbackRate: Int,
        outboundProxy: String?,
        listener: NativeListener,
    ): Long = phoneStart(
        user, password, domain, port, transport, playbackRate, outboundProxy, 0, 0L, null, null, null, null, listener,
    )

    /**
     * Starts a Bridge, the audio hub of the phones that name it; throws [NativeException] when the
     * Core refuses. [toneHz] non-zero: the Bridge's microphone is that tone. [playbackRate]: as for a phone.
     */
    external fun bridgeStart(playbackRate: Int, toneHz: Int, listener: NativeBridgeListener): Long

    /** `WS_ERR_WRONG_STATE` while a started phone still names the bridge; frees it on 0. */
    external fun bridgeStop(bridge: Long): Int

    external fun bridgePushAudio(bridge: Long, samples: ShortArray, frames: Int, sampleRate: Int, channels: Int): Int

    /**
     * The commands that name a call: `WS_ERR_NO_SUCH_CALL` (which does not prove that it has ended) and no change
     * when [call] is not the current call of [phone] in the Core.
     */
    external fun bridgeFocusCall(bridge: Long, phone: Long, call: Long): Int
    external fun bridgeSplitCall(bridge: Long, phone: Long, call: Long): Int
    external fun bridgeHoldCall(bridge: Long, phone: Long, call: Long): Int

    /** `calls[i]` is the call of `phones[i]`; all are checked before anything changes. */
    external fun bridgeMergeCalls(bridge: Long, phones: LongArray, calls: LongArray): Int

    /** Blocks until the stopped event was delivered. Frees the phone: no other call on it afterwards. */
    external fun phoneStop(phone: Long): Int

    /** Returns the call id; throws [NativeException] when the Core refuses. */
    external fun dial(phone: Long, target: String, video: Boolean): Long

    /**
     * Sends a SIP MESSAGE of [body] (copied) to [target]; returns the message's id, which one sent (4) or failed (5)
     * event carries. Throws [NativeException] when the Core refuses: an empty body, a NUL in [target] or [contentType],
     * not registered, stopped.
     */
    external fun sendMessage(phone: Long, target: String, contentType: String, body: ByteArray): Long

    /**
     * The end-to-end commands. Each waits for the `E2E_STATE_CHANGED` event its change makes (or one that runs or is
     * queued), so none may run on a thread of the Core: there the Core answers `WS_ERR_IN_CALLBACK`.
     * [e2eSendText] returns the text's id, which one E2E sent (8) or failed (10), and later delivered (9), event
     * carries; [e2eSafetyNumber] the 71 characters; [e2eExport] the state. These three throw [NativeException] when the
     * Core refuses; the decisions answer the `WsStatus`.
     */
    external fun e2eSendText(phone: Long, to: String, text: String): Long
    external fun e2eAcceptIdentity(phone: Long, peer: String, safetyNumber: String): Int
    external fun e2eRejectIdentity(phone: Long, peer: String, safetyNumber: String): Int
    external fun e2eSafetyNumber(phone: Long, peer: String): String
    external fun e2eExport(phone: Long): ByteArray

    external fun answer(phone: Long, call: Long, video: Boolean): Int
    external fun decline(phone: Long, call: Long): Int
    external fun hangUp(phone: Long, call: Long): Int
    external fun hold(phone: Long, call: Long): Int
    external fun resume(phone: Long, call: Long): Int
    external fun sendDtmf(phone: Long, call: Long, digits: String): Int
    external fun setMuted(phone: Long, muted: Boolean): Int
    external fun setCameraEnabled(phone: Long, enabled: Boolean): Int
    external fun setInputs(phone: Long, audio: Int, video: Int): Int

    /** The device is on another network, and the phone goes on from there: `WS_ERR_WRONG_STATE` when it was not made to. */
    external fun networkChanged(phone: Long): Int

    /**
     * Another list of servers for ICE, as in [phoneStart], in place of the phone's: for the calls that begin after it.
     * A list that is refused changes nothing.
     */
    @Suppress("LongParameterList")
    external fun setIceServers(
        phone: Long,
        kinds: IntArray,
        hosts: Array<String>,
        ports: IntArray,
        users: Array<String>,
        passwords: Array<String>,
    ): Int

    /** The `WsStats` fields in header order after `struct_size`; null when the Core refuses. */
    external fun stats(phone: Long, call: Long): LongArray?

    external fun pushAudio(phone: Long, samples: ShortArray, frames: Int, sampleRate: Int, channels: Int): Int

    /**
     * The buffers must be direct; nothing is copied. Each plane is read from the buffer's start
     * (its address, not its position: [CoreBridge] passes a slice), and a buffer whose capacity is
     * below what the Core reads (`stride * (rows - 1)` plus one row) is refused with
     * `WS_ERR_INVALID_ARGUMENT`. A plane the format does not use is null with stride 0.
     */
    @Suppress("LongParameterList")
    external fun pushVideo(
        phone: Long,
        format: Int,
        width: Int,
        height: Int,
        rotation: Int,
        plane0: ByteBuffer,
        stride0: Int,
        plane1: ByteBuffer?,
        stride1: Int,
        plane2: ByteBuffer?,
        stride2: Int,
    ): Int

    /** Keeps a frame past its callback; the result is released with [frameRelease] exactly once. */
    external fun frameRetain(frame: Long): Long
    external fun frameRelease(frame: Long)
    external fun frameWidth(frame: Long): Int
    external fun frameHeight(frame: Long): Int

    /** Writes the picture into the direct buffer [dst] as [format] (`WS_PIXEL_*`), [stride] bytes per row. */
    external fun frameCopy(frame: Long, format: Int, dst: ByteBuffer, stride: Int): Int

    external fun statusText(status: Int): String
}
