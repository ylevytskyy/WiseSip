package org.wisesip

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.completeWith

/** The id the phone gave a message when it took it. Ids belong to one phone. */
@JvmInline
value class MessageId(val value: Long)

/** The far end took the message: [status] is the 2xx the server answered. */
data class MessageReceipt(val id: MessageId, val status: Int)

/**
 * The message did not go, or the far end did not take it. [status] is the refusal the server answered; null when there
 * was none (a timeout, a lost connection, the phone stopped).
 */
class MessageFailure(val id: MessageId, val status: Int?, val reason: String) :
    Exception("The message was not taken: ${status ?: "no answer"} $reason") {
    override fun equals(other: Any?) =
        other is MessageFailure && other.id == id && other.status == status && other.reason == reason

    override fun hashCode() = (id.hashCode() * 31 + (status ?: 0)) * 31 + reason.hashCode()
}

/** A message that arrived. The SDK never logs it and keeps none: [toString] shows the length of the body only. */
class IncomingMessage(
    /** The sender: a SIP URI for a plain message (`sip:1002@host`), `user@host` for an encrypted text. */
    val from: String,
    val displayName: String?,
    /** As the sender wrote it, with its parameters (`text/plain; charset=UTF-8`). */
    val contentType: String,
    body: ByteArray,
    /** The Date header, as it came; null when there was none. */
    val date: String?,
    /** False for a plain message; true for an end-to-end text. */
    val isEncrypted: Boolean,
    /** The sender's id of an end-to-end text (its [MessageEvent.Delivered] at the sender names it); null for a plain message. */
    val senderMessageId: MessageId? = null,
) {
    private val bytes = body.copyOf()

    /** The raw bytes; a copy each time. */
    val body: ByteArray get() = bytes.copyOf()

    /** The body as UTF-8 when the content type is `text/` something and the bytes are UTF-8, else null. */
    val text: String?
        get() {
            if (!contentType.trim().lowercase().startsWith("text/")) return null
            val decoder = Charsets.UTF_8.newDecoder()
                .onMalformedInput(java.nio.charset.CodingErrorAction.REPORT)
                .onUnmappableCharacter(java.nio.charset.CodingErrorAction.REPORT)
            return try {
                decoder.decode(java.nio.ByteBuffer.wrap(bytes)).toString()
            } catch (_: java.nio.charset.CharacterCodingException) {
                null
            }
        }

    override fun equals(other: Any?) =
        other is IncomingMessage && other.from == from && other.displayName == displayName &&
            other.contentType == contentType && other.bytes.contentEquals(bytes) && other.date == date &&
            other.isEncrypted == isEncrypted && other.senderMessageId == senderMessageId

    override fun hashCode() =
        listOf(from, displayName, contentType, bytes.contentHashCode(), date, isEncrypted, senderMessageId).hashCode()

    override fun toString() =
        "IncomingMessage(from=$from, contentType=$contentType, body=${bytes.size} bytes, encrypted=$isEncrypted)"
}

/**
 * What [Phone.messages] tells. [Received] is raised for plain and end-to-end text ([IncomingMessage.isEncrypted] tells
 * them apart); the others belong to end-to-end text only.
 */
sealed interface MessageEvent {
    data class Received(val message: IncomingMessage) : MessageEvent

    /** End-to-end: the far end decrypted the text with this id. */
    data class Delivered(val id: MessageId) : MessageEvent

    data class Trusted(val peer: String, val safetyNumber: String) : MessageEvent

    /**
     * End-to-end: the peer's key changed; its texts are held and sending to it throws [PhoneError.WrongState] until the
     * identity is accepted or rejected. An identity still awaiting a decision is raised again at every start from a
     * saved state, possibly more than once: match on the safety number, not on the event.
     */
    data class KeyChanged(val peer: String, val safetyNumber: String) : MessageEvent

    data class Undecryptable(val peer: String) : MessageEvent

    /**
     * End-to-end: the app's [EndToEnd.save] threw [cause] for a new state. The Core goes on with that state, which was
     * not kept: a start from the last saved one is a start from an older state.
     */
    data class StateSaveFailed(val cause: Throwable) : MessageEvent
}

/**
 * Matches the outcomes the Core reports to the calls that wait for them, whichever comes first: an outcome that arrives
 * before its waiter is kept until the waiter asks. When the phone has stopped, every open waiter fails.
 */
internal class MessageOutcomes {
    private sealed interface Slot {
        class Early(val result: Result<MessageReceipt>) : Slot
        class Waiting(val waiter: CompletableDeferred<MessageReceipt>) : Slot

        /** The waiter was cancelled; the outcome, when it comes, is dropped. */
        data object Abandoned : Slot
    }

    /**
     * The Core counts plain and encrypted ids apart, so an id names a message only together with its kind.
     */
    private data class Key(val id: Long, val encrypted: Boolean)

    private val lock = Any()
    private val slots = HashMap<Key, Slot>()
    private var closed = false

    /** An outcome of the Core: it goes to the waiter of its id, or is kept for it. [result] fails with [MessageFailure]. */
    fun settle(id: MessageId, result: Result<MessageReceipt>, encrypted: Boolean = false) {
        val key = Key(id.value, encrypted)
        val waiter = synchronized(lock) {
            when (val slot = slots[key]) {
                is Slot.Waiting -> slot.waiter.also { slots.remove(key) }
                Slot.Abandoned -> null.also { slots.remove(key) }
                is Slot.Early -> null
                null -> null.also { slots[key] = Slot.Early(result) }
            }
        }
        waiter?.completeWith(result)
    }

    /** The phone has stopped: every open waiter fails, and so does every later one that has no outcome. */
    fun close() {
        val open = synchronized(lock) {
            closed = true
            val open = slots.filterValues { it is Slot.Waiting }
            open.keys.forEach(slots::remove)
            open
        }
        for ((key, slot) in open) (slot as Slot.Waiting).waiter.completeExceptionally(stopped(MessageId(key.id)))
    }

    /** True when an outcome for [id] is held for a waiter that has not come yet. */
    fun holdsOutcome(id: MessageId, encrypted: Boolean = false) =
        synchronized(lock) { slots[Key(id.value, encrypted)] is Slot.Early }

    /** The outcome of [id]; throws [MessageFailure]. Cancelling the wait drops the outcome when it comes. */
    suspend fun outcome(id: MessageId, encrypted: Boolean = false): MessageReceipt {
        val key = Key(id.value, encrypted)
        val waiter = CompletableDeferred<MessageReceipt>()
        val now = synchronized(lock) {
            when (val slot = slots[key]) {
                is Slot.Early -> slot.result.also { slots.remove(key) }
                else -> if (closed) Result.failure(stopped(id)) else null.also { slots[key] = Slot.Waiting(waiter) }
            }
        }
        if (now != null) return now.getOrThrow()
        try {
            return waiter.await()
        } catch (e: kotlinx.coroutines.CancellationException) {
            synchronized(lock) {
                val slot = slots[key]
                if (slot is Slot.Waiting && slot.waiter === waiter) slots[key] = Slot.Abandoned
            }
            throw e
        }
    }

    private fun stopped(id: MessageId) = MessageFailure(id, null, "the phone stopped")
}
