package org.wisesip.expo

import android.content.Context
import expo.modules.kotlin.exception.CodedException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.wisesip.Account
import org.wisesip.AccountEvent
import org.wisesip.Accounts
import org.wisesip.Call
import org.wisesip.CallState
import org.wisesip.EndToEnd
import org.wisesip.IceServer
import org.wisesip.MediaOptions
import org.wisesip.MessageEvent
import org.wisesip.MessageFailure
import org.wisesip.Phone
import org.wisesip.PhoneError
import org.wisesip.PhoneException

/** A refusal of the SDK: its code is the `PhoneError` case name, which the TypeScript wrapper turns into a `PhoneException`. */
class PhoneRefused(code: String) : CodedException(code, "The Core refused the command: $code", null) {
    constructor(error: PhoneError) : this(errorCode(error))
}

/** A refusal of the E2E store, with the code of [EndToEndStore.Failure]: `stateUnreadable`, `stateFileLocked` or `endToEndStore`. */
class EndToEndRefused(failure: EndToEndStore.Failure) : CodedException(failure.code, failure.message, null)

/** Runs [body]; what the SDK refuses with becomes a [PhoneRefused]. */
inline fun <T> refuse(body: () -> T): T = try {
    body()
} catch (e: PhoneException) {
    throw PhoneRefused(e.error)
}

/** The one `Accounts` of the app and the coroutine that turns its events into JavaScript events (the Kotlin twin of the Swift `PhoneHost`). */
class PhoneHost(private val context: Context, private val emit: (name: String, payload: Map<String, Any?>) -> Unit) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val lock = Any()

    @Volatile private var accounts: Accounts? = null
    private var pump: Job? = null

    /**
     * Makes the one `Accounts`. One that exists (of this host, or of the host of a module that a reload left behind) is stopped first and
     * replaced, so a new JavaScript run never meets a refusal for the old one and the old one never keeps the microphone.
     */
    suspend fun create(media: String, microphoneToneHz: Int = 0) = transitions.withLock { createNow(media, microphoneToneHz) }

    private suspend fun createNow(media: String, microphoneToneHz: Int) {
        val synthetic = media == "synthetic"
        Live.host?.takeIf { it !== this }?.stopNow()
        stopNow()
        synchronized(lock) {
            if (accounts != null) throw PhoneRefused(PhoneError.InvalidArgument)
            // Synthetic media: the Core's test-pattern camera and a 440 Hz microphone tone (as the macOS demo's --synthetic).
            // A tone given by the caller (more than 0) replaces that default, with either media mode.
            val made = refuse { Accounts(if (synthetic) MediaOptions.Synthetic else MediaOptions.Automatic, context, if (microphoneToneHz > 0) microphoneToneHz else if (synthetic) 440 else 0) }
            accounts = made
            Live.host = this
            // Undispatched: the collector is there before the first add, so no event is missed.
            pump = scope.launch(start = CoroutineStart.UNDISPATCHED) {
                made.events.collect { event ->
                    val phone = phoneId(event.account)
                    when (event) {
                        is AccountEvent.RegistrationChanged -> emit("onRegistrationChanged", registrationPayload(phone, event.registration))
                        is AccountEvent.Incoming -> emit("onCallEvent", mapOf("type" to "incoming", "account" to phone, "call" to callInfo(phone, event.call)))
                        is AccountEvent.CallChanged -> emit("onCallEvent", mapOf("type" to "call", "account" to phone, "call" to callInfo(phone, event.call)))
                        is AccountEvent.ModeChanged -> emit(
                            "onCallEvent",
                            mapOf("type" to "mode", "account" to phone, "callId" to callId(phone, event.call.id), "mode" to modeName(event.mode)),
                        )
                        is AccountEvent.Message -> when (event.event) {
                            // Never raised: the host's save does not throw; it handles its own failures (stateSaveFailed below).
                            is MessageEvent.StateSaveFailed -> {}
                            else -> emit("onMessageEvent", messagePayload(phone, event.event))
                        }
                    }
                }
            }
        }
    }

    private fun current(): Accounts = accounts ?: throw PhoneRefused(PhoneError.Stopped)

    private fun phoneNamed(id: String): Phone =
        current().phones.value.firstOrNull { it.account?.let(::phoneId) == id } ?: throw PhoneRefused(PhoneError.InvalidArgument)

    /** The call a `<PhoneId>/<core id>` names; one that is over, or never was, is `noSuchCall`. */
    private fun call(id: String): Call {
        val accounts = current()
        val (phoneName, number) = parseCallId(id) ?: throw PhoneRefused(PhoneError.NoSuchCall)
        val phone = accounts.phones.value.firstOrNull { it.account?.let(::phoneId) == phoneName } ?: throw PhoneRefused(PhoneError.NoSuchCall)
        return phone.calls.value.firstOrNull { it.id == number } ?: throw PhoneRefused(PhoneError.NoSuchCall)
    }

    /** The call a view draws; null when there is none of that id (yet). */
    fun liveCall(id: String): Call? = try { call(id) } catch (_: PhoneRefused) { null }

    fun add(account: Account): String {
        refuse { current().add(account) }
        return phoneId(account)
    }

    suspend fun remove(phone: String) {
        val accounts = current()
        val account = accounts.list.value.firstOrNull { phoneId(it) == phone } ?: return
        refuse { accounts.remove(account) }
    }

    fun list(): List<Map<String, Any?>> = current().list.value.map(::accountPayload)

    fun calls(): List<Map<String, Any?>> = current().phones.value.flatMap { phone ->
        val name = phone.account?.let(::phoneId) ?: ""
        phone.calls.value.filter { it.state.value !is CallState.Ended }.map { callInfo(name, it) }
    }

    fun startCall(phone: String, target: String, video: Boolean): String {
        val account = phoneNamed(phone).account ?: throw PhoneRefused(PhoneError.InvalidArgument)
        val made = refuse { current().startCall(account, target, video) }
        return callId(phoneId(account), made.id)
    }

    fun answer(id: String, video: Boolean) { val c = call(id); refuse { c.answer(video) } }
    fun decline(id: String) { val c = call(id); refuse { c.decline() } }
    fun hangUp(id: String) { val c = call(id); refuse { c.hangUp() } }
    fun hold(id: String) { val c = call(id); val a = current(); refuse { a.hold(c) } }
    fun resume(id: String) { val c = call(id); refuse { c.resume() } }
    fun sendDtmf(id: String, digits: String) { val c = call(id); refuse { c.sendDtmf(digits) } }
    fun split(id: String) { val c = call(id); val a = current(); refuse { a.split(c) } }
    fun focus(id: String) { val c = call(id); val a = current(); refuse { a.focus(c) } }

    fun merge(ids: List<String>) {
        val a = current()
        val calls = ids.map { call(it) }
        refuse { a.merge(calls) }
    }

    fun setMuted(phone: String, muted: Boolean) { phoneNamed(phone).isMuted = muted }
    fun setCameraEnabled(phone: String, enabled: Boolean) { phoneNamed(phone).isCameraEnabled = enabled }
    fun setIceServers(phone: String, servers: List<IceServer>) { val p = phoneNamed(phone); refuse { p.setIceServers(servers) } }

    suspend fun stats(id: String): Map<String, Any?>? {
        val c = try { call(id) } catch (_: PhoneRefused) { return null }
        return c.stats()?.let(::statsPayload)
    }

    /** Stops every phone and the Bridge; returns the first refusal's code, null when none. */
    suspend fun stop(): String? = transitions.withLock { stopNow() }

    /** [stop] from the end of the module (a reload): it does not wait for anyone and nobody waits for it. */
    fun stopInBackground() {
        endScope.launch { stop() }
    }

    // End-to-end text

    /**
     * Adds [account] with end-to-end text whose key and state [namespace]'s store keeps. The state is saved on the Core's thread inside
     * its callback, before it returns; a save that fails stops the account, deletes the file (or leaves the stale marker) and then tells
     * JavaScript `stateSaveFailed`. Refused `invalidArgument` while the account runs (it owns its file).
     */
    suspend fun addWithEndToEnd(account: Account, namespace: String): Map<String, Any?> = endToEndLock.withLock {
        val accounts = current()
        val id = phoneId(account)
        if (accounts.list.value.any { phoneId(it) == id }) throw PhoneRefused(PhoneError.InvalidArgument)
        val store = store(namespace)
        val start = try {
            withContext(Dispatchers.IO) { store.start(account.user) }
        } catch (e: EndToEndStore.Failure) {
            throw EndToEndRefused(e)
        }
        val generation = starts.begin(namespace, account.user)
        val user = account.user
        val emit = emit
        // The Core's thread: write and return; never the phone, never wait for another thread.
        val save: (ByteArray) -> Unit = { blob ->
            val saved = try { store.save(blob, user) } catch (_: Throwable) { false }
            if (!saved) endScope.launch { stateSaveFailed(account, id, namespace, generation, store, emit) }
        }
        refuse { accounts.add(account, endToEnd = EndToEnd(start.key, start.state, save)) }
        mapOf("phone" to id, "newIdentity" to start.newIdentity)
    }

    private fun endToEndPhone(phone: String): Pair<Accounts, Phone> {
        val accounts = current()
        return accounts to phoneNamed(phone)
    }

    /**
     * Resolves with `<PhoneId>/<core id>` once the PBX took the text (the `delivered` event names the same id), or with
     * [sendFailurePayload] when it did not go; other refusals throw their `PhoneError`.
     */
    suspend fun sendText(phone: String, to: String, text: String): Any {
        val (accounts, found) = endToEndPhone(phone)
        val account = found.account ?: throw PhoneRefused(PhoneError.InvalidArgument)
        return try {
            messageId(phone, accounts.sendMessage(account, to, text).id)
        } catch (failure: MessageFailure) {
            sendFailurePayload(failure)
        } catch (e: PhoneException) {
            throw PhoneRefused(e.error)
        }
    }

    suspend fun decide(phone: String, peer: String, safetyNumber: String, accept: Boolean) {
        val (_, found) = endToEndPhone(phone)
        try {
            if (accept) found.acceptIdentity(peer, safetyNumber) else found.rejectIdentity(peer, safetyNumber)
        } catch (e: PhoneException) {
            throw PhoneRefused(e.error)
        }
    }

    /** Null while no identity of [peer] is trusted (the SDK's `invalidArgument`). Off the main thread: it may wait for a running save. */
    suspend fun safetyNumber(phone: String, peer: String): String? {
        val (_, found) = endToEndPhone(phone)
        return withContext(Dispatchers.IO) {
            try {
                found.safetyNumber(peer)
            } catch (e: PhoneException) {
                if (e.error == PhoneError.InvalidArgument) null else throw PhoneRefused(e.error)
            }
        }
    }

    /** Deletes the key, state and marker of [user] under [namespace]; refused (`wrongState`) while an account of [user] runs. */
    suspend fun forgetEndToEnd(namespace: String, user: String) = endToEndLock.withLock {
        if (accounts?.list?.value?.any { it.user == user } == true) throw PhoneRefused(PhoneError.WrongState)
        starts.retire(namespace, user)  // a late failure of an old start leaves the next one alone
        try {
            withContext(Dispatchers.IO) { store(namespace).forget(user) }
        } catch (e: EndToEndStore.Failure) {
            throw EndToEndRefused(e)
        }
    }

    private fun store(namespace: String): EndToEndStore = synchronized(stores) {
        stores.getOrPut(namespace) { EndToEndStore.onDevice(namespace, context.filesDir) }
    }

    private suspend fun stopNow(): String? {
        val stopping = synchronized(lock) { accounts.also { accounts = null } } ?: return null
        if (Live.host === this) Live.host = null
        val pumping = pump
        pump = null
        val refusal = try {
            stopping.stop()
            null
        } catch (e: PhoneException) {
            errorCode(e.error)
        }
        // The events end once the Bridge has stopped; when it refused they stay open, so the wait is bounded.
        if (pumping != null && withTimeoutOrNull(3000) { pumping.join() } == null) pumping.cancel()
        return refusal
    }

    private companion object {
        /** Create and stop run one at a time, across hosts: a reload makes a new module (and host) while the old host is still stopping. */
        val transitions = Mutex()
        val endScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

        /** The stores, one per namespace, shared by every host: a reload keeps what a store holds in memory. */
        val stores = HashMap<String, EndToEndStore>()

        /** Per namespace and user: the start that owns the state file now. A failed save of an older start changes nothing. */
        val starts = EndToEndStore.Starts()

        /** E2E starts, forgets and the handling of a failed save run one at a time, so a start waits for a failure being handled. */
        val endToEndLock = Mutex()

        /**
         * A save of the start [generation] failed: the account stops (on whichever host has it now), its file goes, and JavaScript hears
         * `stateSaveFailed`. Nothing happens when a later start owns the file or this start's failure was handled already.
         */
        suspend fun stateSaveFailed(
            account: Account, phone: String, namespace: String, generation: Long, store: EndToEndStore,
            emit: (name: String, payload: Map<String, Any?>) -> Unit,
        ) = endToEndLock.withLock {
            if (!starts.claim(namespace, account.user, generation)) return@withLock
            val accounts = Live.host?.accounts
            if (accounts != null && accounts.list.value.any { phoneId(it) == phone }) {
                try { accounts.remove(account) } catch (_: Exception) {}
            }
            withContext(Dispatchers.IO) { store.saveFailed(account.user) }
            emit("onMessageEvent", messagePayload(phone, MessageEvent.StateSaveFailed(IllegalStateException("save failed"))))
        }
    }
}
