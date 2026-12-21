package org.wisesip

/**
 * The end-to-end text of a phone: the app's key, the state it saved last, and where the SDK hands each new state.
 *
 * The SDK saves nothing and logs nothing: the key and the state are the app's. [toString] shows their lengths only.
 */
class EndToEnd(
    /**
     * Exactly 32 bytes, the app's own; it seals the state. Any other length makes the start throw
     * [PhoneError.InvalidArgument].
     */
    key: ByteArray,
    /**
     * The last blob [save] was given for this key; null for a new identity. A blob that is empty, damaged or made with
     * another key makes the start throw [PhoneError.InvalidArgument].
     */
    state: ByteArray?,
    /**
     * Called with each new state, on a thread of the Core, inside its event callback, and the Core sends nothing that
     * depends on the state until it returns: keep the blob (to a file, the Keystore) before you return. It must return
     * quickly, must not call the phone (the Core answers [PhoneError.InCallback]) and must not wait for a thread that
     * sends, decides ([Phone.acceptIdentity], [Phone.rejectIdentity]) or reads ([Phone.safetyNumber],
     * [Phone.exportEndToEndState]): each of those waits for it. When it throws, the SDK catches it and the phone's
     * messages get [MessageEvent.StateSaveFailed] with the cause; the Core goes on with the state it was not able to keep.
     */
    internal val save: (ByteArray) -> Unit,
) {
    internal val key: ByteArray = key.copyOf()
    internal val state: ByteArray? = state?.copyOf()

    override fun toString() = "EndToEnd(key=${key.size} bytes, state=${state?.let { "${it.size} bytes" } ?: "none"})"
}
