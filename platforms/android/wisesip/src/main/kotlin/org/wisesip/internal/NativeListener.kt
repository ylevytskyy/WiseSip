package org.wisesip.internal

/**
 * What the Core reports, called on the Core's own threads (the library attaches them to the JVM
 * as daemon threads). A method must return quickly and never wait for another Core call to
 * finish; a Java exception thrown by a method is cleared and logged by the library.
 */
internal interface NativeListener {
    /**
     * One event of the phone. The registration fields always hold the registration as it is now;
     * the call fields hold zeros and empty strings unless [kind] is the call event (2).
     * [sipCallId] is the Call-ID header of the call's INVITE.
     *
     * The message fields (from [messageId] on) are those of `WsEvent` for the message and E2E kinds (4 to 14), zeros,
     * empty strings and nulls for the others: [messageId] the id of a sent message or text; [from] the sender or the
     * peer; [displayName] null when the sender has none; [contentType]; [body] the raw bytes (a received message, an
     * E2E text, an E2E state), null when there are none; [date] the Date header, null when there is none;
     * [messageStatus] the SIP status (0 when there was none); [messageReason] why it failed; [safetyNumber] of an E2E
     * trusted or key-changed event, else null. The arrays and strings are the listener's to keep.
     *
     * [iceStream]: the stream whose way ICE has lost, not found or got back ([change] 10, 11 and 12): 1 audio, 2 video;
     * 0 for every other change.
     */
    @Suppress("LongParameterList")
    fun onEvent(
        kind: Int,
        change: Int,
        regState: Int,
        regStatus: Int,
        regExpires: Int,
        regReason: String,
        callId: Long,
        direction: Int,
        state: Int,
        video: Boolean,
        held: Boolean,
        remoteHeld: Boolean,
        answered: Boolean,
        end: Int,
        sipStatus: Int,
        remote: String,
        reason: String,
        report: String,
        sipCallId: String,
        messageId: Long,
        from: String,
        displayName: String?,
        contentType: String,
        body: ByteArray?,
        date: String?,
        messageStatus: Int,
        messageReason: String,
        safetyNumber: String?,
        iceStream: Int,
    )

    /** 20 ms of received audio, mono, at [sampleRate]. The array is the listener's to keep. */
    fun onAudio(callId: Long, samples: ShortArray, sampleRate: Int)

    /** A decoded picture. [frame] is valid during this call only; `Native.frameRetain` keeps it. */
    fun onVideo(callId: Long, frame: Long)
}

/**
 * What a Bridge reports, called on the Bridge's own events thread (attached to the JVM as a daemon
 * thread). A method must return quickly; a Java exception it throws is cleared and logged.
 */
internal interface NativeBridgeListener {
    /** 20 ms of the Bridge's speaker, mono, at the Bridge's playback rate. The array is the listener's to keep. */
    fun onAudio(samples: ShortArray, sampleRate: Int)

    /** The leg of [phone] (the handle of `Native.phoneStart`) is now in [mode] (`WS_LEG_*`, 0 to 3). */
    fun onMode(phone: Long, mode: Int)
}
