package org.wisesip.push

import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.content.pm.ApplicationInfo
import android.content.pm.PackageManager
import android.database.Cursor
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.util.Log
import com.google.firebase.messaging.FirebaseMessaging
import com.google.firebase.messaging.RemoteMessage
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import org.wisesip.Account
import org.wisesip.MediaOptions
import org.wisesip.Phone
import org.wisesip.PhoneError
import org.wisesip.PhoneException
import org.wisesip.Registration
import org.wisesip.RegistrationFailedException
import org.wisesip.telecom.IncomingCallUiConfig
import org.wisesip.telecom.TelecomConfig
import org.wisesip.telecom.enableIncomingCallUi
import org.wisesip.telecom.enableTelecom

private const val TAG = "WiseSipPush"

/**
 * Sign-in that survives a restart, and a phone that rings when the app is closed. The app adds the
 * `google-services.json` of its Firebase project and the manifest line
 * `<meta-data android:name="org.wisesip.push.gateway" android:value="https://..."/>` (or calls [install]), then [signIn].
 */
object PushCalls {
    internal const val GATEWAY_META = "org.wisesip.push.gateway"

    private val mutablePhone = MutableStateFlow<Phone?>(null)

    @Volatile
    internal var applicationContext: Context? = null

    private var engine: PushEngine? = null
    private var coordinator: WakeCoordinator? = null
    private var gatewayUrl: String? = null
    private var uiConfig = IncomingCallUiConfig()

    /** The phone while the app is in the foreground (or a call is on), signed in; null when signed out or asleep. */
    val phone: StateFlow<Phone?> get() = mutablePhone

    /**
     * What the app does with a Firebase message that is not the SDK's, so that its own messages keep working (the SDK's
     * service is the app's only `FirebaseMessagingService`). Called on the service's thread.
     */
    @Volatile
    var onOtherMessage: ((RemoteMessage) -> Unit)? = null

    /** Which phone media the signed-in phone uses; the emulator test sets [MediaOptions.Synthetic]. */
    @Volatile
    internal var media: MediaOptions = MediaOptions.Automatic

    /** Replaces the Firebase token; the emulator test and the sample without a `google-services.json` pass a fixed one. */
    @Volatile
    internal var tokenSource: TokenSource = FirebaseTokenSource

    /**
     * Sets the gateway's address (HTTPS) and the look of the incoming-call UI. May be left out when the manifest carries
     * the `org.wisesip.push.gateway` meta-data. Call it once, at the app's start.
     */
    fun install(context: Context, gatewayUrl: String, incomingUi: IncomingCallUiConfig = IncomingCallUiConfig()) {
        synchronized(this) {
            applicationContext = context.applicationContext
            this.gatewayUrl = gatewayUrl
            uiConfig = incomingUi
            engine = null
            coordinator = null
        }
        engine()
    }

    /**
     * Enrols the account at the gateway, stores it (encrypted) for the next start and starts a phone that registers at the
     * gateway, with Telecom and the incoming-call UI on. Throws [PhoneException] when the PBX refuses the account
     * ([PhoneError.NotRegistered]) or the gateway's address is not allowed ([PhoneError.InvalidArgument]).
     *
     * The phone that runs is stopped first, with its calls. When it cannot be (see [signOut]) or the gateway refuses the
     * account, the sign-in before stays. Once the gateway has taken the account, the sign-in before is gone; a failure or
     * a cancellation after that signs out. A cancellation while the gateway is asked waits for its answer.
     */
    suspend fun signIn(account: Account): Phone = engine().signIn(account)

    /**
     * Stops the phone, and removes the device at the gateway and the stored sign-in. Throws [IllegalStateException] when
     * the system has no thread for the phone's stop: the sign-in stays and the phone still runs, and rings, but has no
     * microphone, speaker or camera. Call this again; until a stop succeeds it is also tried when the app goes to the
     * foreground or background, for a push, when the phone's calls change, and with growing pauses for about 80 minutes,
     * and no other phone starts. If another occasion stops it first, the sign-in is still there, and a phone can start
     * for it again in the foreground or for a push: the sign-out is undone until this is called again.
     */
    suspend fun signOut() = engine().signOut()

    /** The engine, made on first use from what [install] or the manifest says. */
    internal fun engine(): PushEngine = synchronized(this) {
        engine?.let { return it }
        val context = applicationContext ?: error("PushCalls has no context: the app's manifest must keep the module's provider")
        val url = gatewayUrl ?: manifestGateway(context)
            ?: error("PushCalls has no gateway: call PushCalls.install or add <meta-data android:name=\"$GATEWAY_META\" android:value=\"https://...\"/>")
        val debuggable = context.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0
        val made = PushEngine(
            gateway = GatewayClient(url, debuggable),
            store = KeystoreAccountStore(context),
            pending = PreferencesPendingDelete(context),
            tokens = { tokenSource.token() },
            phones = SystemPhoneFactory(context) { media },
            ui = SystemIncomingUi(context, uiConfig),
            phoneState = mutablePhone,
            scope = CoroutineScope(SupervisorJob() + Dispatchers.Default),
        )
        engine = made
        coordinator = WakeCoordinator(made, SystemConnectingService(context, uiConfig), CoroutineScope(SupervisorJob() + Dispatchers.Default))
        Handler(Looper.getMainLooper()).post { AppLifecycle { made.setForeground(it) }.start() }
        made
    }

    /** The coordinator of the engine of [engine]. */
    internal fun coordinator(): WakeCoordinator {
        engine()
        return synchronized(this) { coordinator!! }
    }

    /** For the instrumented test: this engine and coordinator instead of the ones the manifest would make. */
    internal fun useForTest(engine: PushEngine, coordinator: WakeCoordinator) = synchronized(this) {
        this.engine = engine
        this.coordinator = coordinator
    }

    /** A push of the gateway reached the service: handled by the coordinator; false when it was handled before. */
    internal fun wake(push: WakePush): Boolean = coordinator().onPush(push)

    /** FCM gave the device a new token. */
    internal fun newToken(token: String) {
        val engine = try {
            engine()
        } catch (e: IllegalStateException) {
            // No gateway is set: nobody can be signed in with this module.
            Log.i(TAG, "a new FCM token and no gateway: ${e.message}")
            return
        }
        engine.onNewToken(token)
    }

    private fun manifestGateway(context: Context): String? = try {
        context.packageManager.getApplicationInfo(context.packageName, PackageManager.GET_META_DATA)
            .metaData?.getString(GATEWAY_META)
    } catch (_: PackageManager.NameNotFoundException) {
        null
    }
}

/** Gives [PushCalls] the application context before the app's own code runs. */
class PushInitProvider : ContentProvider() {
    override fun onCreate(): Boolean {
        PushCalls.applicationContext = context?.applicationContext
        return true
    }

    override fun query(uri: Uri, projection: Array<String>?, selection: String?, selectionArgs: Array<String>?, sortOrder: String?): Cursor? = null
    override fun getType(uri: Uri): String? = null
    override fun insert(uri: Uri, values: ContentValues?): Uri? = null
    override fun delete(uri: Uri, selection: String?, selectionArgs: Array<String>?): Int = 0
    override fun update(uri: Uri, values: ContentValues?, selection: String?, selectionArgs: Array<String>?): Int = 0
}

/** Where the device's push token comes from: Firebase, or a fixed one in a test or an app without a `google-services.json`. */
internal fun interface TokenSource {
    suspend fun token(): String
}

/** The FCM registration token. Fails with the `IllegalStateException` of Firebase when the app has no `google-services.json`. */
internal object FirebaseTokenSource : TokenSource {
    override suspend fun token(): String = suspendCancellableCoroutine { waiting ->
        try {
            FirebaseMessaging.getInstance().token.addOnCompleteListener { task ->
                val value = task.result
                if (task.isSuccessful && !value.isNullOrEmpty()) {
                    waiting.resume(value)
                } else {
                    waiting.resumeWithException(task.exception ?: IllegalStateException("Firebase gave no token"))
                }
            }
        } catch (e: IllegalStateException) {
            waiting.resumeWithException(e)
        }
    }
}

/**
 * Which device the gateway has not yet confirmed as removed: set when a sign-out starts, cleared when the gateway answers.
 * The secret itself stays in the [AccountStore] until then.
 */
internal interface PendingDelete {
    fun get(): String?

    /** Records [deviceId] as not yet removed, from the time [since] (milliseconds), with no failed try. */
    fun set(deviceId: String, since: Long)
    fun clear()

    /** When the record was made; null for a record of an older version. */
    fun since(): Long?

    /** How many removals the gateway has failed to confirm since. */
    fun failures(): Int
    fun countFailure()
}

internal class MemoryPendingDelete : PendingDelete {
    @Volatile
    private var value: String? = null
    @Volatile
    private var started: Long? = null
    @Volatile
    private var failed = 0
    override fun get() = value
    override fun set(deviceId: String, since: Long) { value = deviceId; started = since; failed = 0 }
    override fun clear() { value = null; started = null; failed = 0 }
    override fun since() = started
    override fun failures() = failed
    override fun countFailure() { failed++ }
}

/** Kept in the app's preferences (no secret in it), so that the next launch still knows. */
internal class PreferencesPendingDelete(context: Context) : PendingDelete {
    private val preferences = context.getSharedPreferences("org.wisesip.push.pending", Context.MODE_PRIVATE)
    override fun get(): String? = preferences.getString(KEY, null)
    override fun set(deviceId: String, since: Long) {
        preferences.edit().putString(KEY, deviceId).putLong(SINCE, since).putInt(FAILURES, 0).commit()
    }
    override fun clear() { preferences.edit().remove(KEY).remove(SINCE).remove(FAILURES).commit() }
    override fun since(): Long? = if (preferences.contains(SINCE)) preferences.getLong(SINCE, 0) else null
    override fun failures(): Int = preferences.getInt(FAILURES, 0)
    override fun countFailure() { preferences.edit().putInt(FAILURES, failures() + 1).commit() }

    private companion object {
        const val KEY = "device"
        const val SINCE = "since"
        const val FAILURES = "failures"
    }
}

/** Starts a phone for an account; a test passes one on a fake Core. */
internal fun interface PhoneFactory {
    fun start(account: Account): Phone
}

internal class SystemPhoneFactory(private val context: Context, private val media: () -> MediaOptions) : PhoneFactory {
    override fun start(account: Account): Phone = Phone(account, media(), context.applicationContext)
}

/** Turns the incoming-call UI of `:wisesip-telecom` on for a phone. */
internal fun interface IncomingUi {
    fun enable(phone: Phone): AutoCloseable
}

internal class SystemIncomingUi(private val context: Context, private val config: IncomingCallUiConfig) : IncomingUi {
    override fun enable(phone: Phone): AutoCloseable {
        val closers = ArrayList<AutoCloseable>()
        try {
            closers += phone.enableTelecom(context, TelecomConfig(config.channelName))
        } catch (e: Exception) {
            // A device without the Telecom feature: the notification still rings.
            Log.w(TAG, "Telecom is not available", e)
        }
        closers += phone.enableIncomingCallUi(context, config)
        return AutoCloseable { closers.forEach { it.close() } }
    }
}

/**
 * The state behind [PushCalls]: the sign-in, the phone and its sleep. [scope] runs what the phone's flows start.
 */
internal class PushEngine(
    private val gateway: GatewayClient,
    private val store: AccountStore,
    private val tokens: TokenSource,
    private val phones: PhoneFactory,
    private val ui: IncomingUi,
    private val phoneState: MutableStateFlow<Phone?>,
    private val scope: CoroutineScope,
    internal val pending: PendingDelete = MemoryPendingDelete(),
    private val clock: () -> Long = System::currentTimeMillis,
    /** A test passes its own. */
    private val lock: Mutex = Mutex(),
) : WakeHost {
    private var closeUi: AutoCloseable? = null
    private var watching: Job? = null

    /**
     * Under [lock]: the phone of [phoneState] has to stop, whatever happens meanwhile. A stop of it has begun, which
     * closes its devices for good, and has not succeeded (or its UI could not be turned on). It is used for nothing, and
     * no other phone starts until it has stopped.
     */
    private var mustStop = false

    /** Under [lock]: what tries again while [mustStop], see [retryLater]. */
    private var retrying: Job? = null
    private var foreground = false
    private val wakes = AtomicInteger()

    /**
     * Stops the phone before, enrols at the gateway, keeps the sign-in and starts the phone; returns when the phone has
     * registered. The gateway keeps one device per user: an enrolment ends the one before of the same user. So the stored
     * sign-in and the gateway's device agree in the end, also when this is cancelled or its answer cannot be stored, with
     * these exceptions. When the reply of an enrolment is lost (a network error), the gateway may have a new device that
     * the app does not know, and the one of the same user's earlier sign-in is gone: sign in again. The removals that are
     * not tried again can fail: that of another user's earlier device, and that of one that could not be stored. And the
     * process can end in between.
     *
     * Until the gateway has enrolled the account, the sign-in before stays: a phone that cannot be stopped (that is
     * thrown) has asked the gateway for nothing, and after a refused enrolment the sign-in before goes on. An enrolment
     * that has begun and the keeping of its answer are not cancelled: a cancellation waits for the gateway. From then on
     * the sign-in before is gone, and a failure or a cancellation leaves nothing behind (no stored sign-in, no phone, no
     * device at the gateway). A removal that the gateway does not confirm is tried again as after [signOut], and a phone
     * that cannot be stopped as [mustStop] says. The device of another user that was signed in before is removed too;
     * that is not tried again.
     */
    suspend fun signIn(account: Account): Phone = lock.withLock {
        // A sign-out the gateway has not confirmed comes first: its secret is in the store, which this sign-in replaces.
        finishPendingLocked()?.let { throw it }
        val token = tokens.token()
        endRetries()
        stopLocked()
        val signedIn = try {
            withContext(NonCancellable) { enrolLocked(account, token) }
        } catch (e: Throwable) {
            evaluate() // the sign-in before is still good
            throw e
        }
        try {
            val phone = startLocked(signedIn.account)
            val reached = phone.registration.first { it !is Registration.Registering }
            if (reached is Registration.Failed) {
                val status = reached.status
                if (status != null) throw RegistrationFailedException(status, reached.reason)
            }
            if (reached !is Registration.Registered) throw PhoneException(PhoneError.NotRegistered)
            phone
        } catch (e: Throwable) {
            withContext(NonCancellable) {
                try {
                    stopLocked()
                } catch (stop: Exception) {
                    e.addSuppressed(stop) // it is tried again later, as [mustStop] says
                }
                pending.set(signedIn.deviceId, clock())
                finishPendingLocked()?.let {
                    Log.w(TAG, "the gateway has not confirmed the removal of the device after a failed sign-in", it)
                }
            }
            throw e
        }
    }

    /** One step, never cancelled in between: the gateway's new device is the one in the store, or is removed again. */
    private suspend fun enrolLocked(account: Account, token: String): StoredSignIn {
        val before = store.load()
        val enrolled = gateway.enrol(account, PLATFORM, token)
        val signedIn = StoredSignIn(account.copy(outboundProxy = enrolled.sipProxy), enrolled.deviceId, enrolled.secret)
        try {
            store.save(signedIn)
        } catch (e: Throwable) {
            try {
                gateway.delete(enrolled.deviceId, enrolled.secret)
            } catch (removal: Exception) {
                // Its secret could not be kept, so this is not tried again.
                Log.w(TAG, "the device of a sign-in that could not be stored could not be removed at the gateway", removal)
            }
            restoreLocked(before?.takeIf { it.account.user != account.user })
            throw e
        }
        // The gateway has replaced the device of the same user, but not that of another one.
        if (before != null && before.account.user != account.user) {
            try {
                gateway.delete(before.deviceId, before.secret)
            } catch (e: Exception) {
                Log.w(TAG, "the device of the user that was signed in before could not be removed at the gateway", e)
            }
        }
        return signedIn
    }

    /**
     * After a save that failed: [good] is the sign-in whose device the gateway still has, if any. When only the file
     * could not be written, the preferences still give the new value, so the old one is put back.
     */
    private fun restoreLocked(good: StoredSignIn?) {
        if (good == null) {
            store.clear()
        } else if (store.load()?.deviceId != good.deviceId) {
            try {
                store.save(good)
            } catch (e: Exception) {
                Log.w(TAG, "the sign-in before is back in memory, but may not be in the file", e)
            }
        }
    }

    init {
        // A launch retries a removal the gateway has not confirmed.
        scope.launch { lock.withLock { finishPendingLocked() } }
    }

    /**
     * Stops the phone and removes the device at the gateway. The stored sign-in is forgotten once the gateway has confirmed;
     * when it does not, the failure is thrown, the secret stays with a pending-delete record, and the next launch, the app
     * coming to the foreground or the next [signIn] retries, until the gateway answers. When the phone cannot be stopped,
     * that is thrown before anything is recorded or asked for: the sign-in stays, and this can be called again.
     */
    suspend fun signOut() = lock.withLock {
        val stored = store.load()
        stopLocked()
        if (stored == null) {
            pending.clear()
            return@withLock
        }
        pending.set(stored.deviceId, clock())
        finishPendingLocked()?.let { throw it }
    }

    /**
     * Retries the removal the gateway has not confirmed; the failure, or null when none is pending any more. The gateway's
     * 403 and 404 (no such device, or not this secret) are final: there is nothing more to remove with this secret.
     */
    private suspend fun finishPendingLocked(): Exception? {
        val id = pending.get() ?: return null
        val stored = store.load()
        if (stored == null || stored.deviceId != id) {
            pending.clear()
            return null
        }
        val since = pending.since() ?: clock().also { pending.set(id, it) }
        if (pending.failures() >= MAX_FAILURES || clock() - since > MAX_AGE_MS) {
            // The gateway has not confirmed for too long: the sign-out is final on this phone, the device may stay at the
            // gateway. The log names the device, never its secret.
            Log.w(TAG, "giving up the removal of device $id at the gateway after ${pending.failures()} failed tries")
            store.clear()
            pending.clear()
            return null
        }
        try {
            gateway.delete(stored.deviceId, stored.secret)
        } catch (e: CancellationException) {
            throw e
        } catch (e: GatewayStatusException) {
            if (e.status !in FINAL_STATUSES) {
                pending.countFailure()
                return e
            }
        } catch (e: Exception) {
            pending.countFailure()
            return e
        }
        store.clear()
        pending.clear()
        return null
    }

    private fun storedForPhone(): StoredSignIn? = if (pending.get() != null) null else store.load()

    /** FCM gave the device a new token: the gateway is told. */
    fun onNewToken(token: String) {
        scope.launch {
            val stored = store.load() ?: return@launch
            try {
                gateway.updateToken(stored.deviceId, stored.secret, token)
            } catch (e: Exception) {
                Log.w(TAG, "the gateway did not take the new push token", e)
            }
        }
    }

    /** True while the app's process shows an activity: then the phone is registered; otherwise it is not (the gateway pushes). */
    fun setForeground(value: Boolean) {
        foreground = value
        evaluate(anew = value)
    }

    override suspend fun phoneForWake(): Phone? {
        wakes.incrementAndGet()
        return lock.withLock {
            try {
                if (mustStop) stopLocked()
                phoneState.value ?: storedForPhone()?.let { startLocked(it.account) }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                Log.w(TAG, "no phone for the push", e)
                null
            }
        }
    }

    override fun wakeEnded() {
        wakes.decrementAndGet()
        evaluate()
    }

    /** Nobody waits for this: what fails is logged, and is tried again later ([retryLater]). [anew]: not as a retry. */
    private fun evaluate(anew: Boolean = false) {
        scope.launch {
            lock.withLock {
                logged {
                    if (pending.get() != null) finishPendingLocked()
                    if (anew) endRetries()
                    followLocked()
                }
            }
        }
    }

    private inline fun logged(action: () -> Unit) {
        try {
            action()
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            Log.w(TAG, "the phone could not be started or stopped", e)
        }
    }

    /**
     * Under [lock], as [mustStop] has been set: [followLocked] after [FIRST_RETRY_MS], then after pauses that double up
     * to [LONGEST_RETRY_MS], [MAX_RETRIES] times (about 80 minutes), until the phone has stopped. One at a time; the
     * foreground, a [signIn] or a stop that succeeds ends it. It keeps nothing awake, so a device that sleeps delays it,
     * and it asks the gateway for nothing. After the last one only an event tries again.
     */
    private fun retryLater() {
        if (retrying != null) return
        retrying = scope.launch {
            var pause = FIRST_RETRY_MS
            repeat(MAX_RETRIES) { n ->
                delay(pause)
                pause = minOf(2 * pause, LONGEST_RETRY_MS)
                lock.withLock {
                    // Ended under the lock, perhaps while this came for it.
                    currentCoroutineContext().ensureActive()
                    logged { followLocked() }
                    if (!mustStop || n == MAX_RETRIES - 1) {
                        retrying = null
                        return@launch
                    }
                }
            }
        }
    }

    /** Under [lock]. */
    private fun endRetries() {
        retrying?.cancel()
        retrying = null
    }

    /**
     * The phone is registered while the app is in the foreground, a wake is under way or a call exists; otherwise it is
     * stopped (it unregisters), so that the gateway pushes. A phone is started again only for a stored sign-in. One that
     * [mustStop] stops first, also with a call, which would have no sound.
     */
    private suspend fun followLocked() {
        val phone = phoneState.value
        val awake = foreground || wakes.get() > 0
        if (phone != null && (mustStop || (!awake && phone.calls.value.isEmpty()))) stopLocked()
        if (awake && phoneState.value == null) storedForPhone()?.let { startLocked(it.account) }
    }

    private fun startLocked(account: Account): Phone {
        val phone = phones.start(account)
        try {
            closeUi = ui.enable(phone)
        } catch (e: Throwable) {
            phoneState.value = phone
            mustStop = true
            retryLater()
            throw e
        }
        phoneState.value = phone
        // Every change of the calls may be the last call ending.
        watching = scope.launch { phone.calls.drop(1).collect { evaluate() } }
        return phone
    }

    /**
     * Everything about the phone goes only once it has stopped: when that fails, or is cancelled, the phone may still run
     * and ring, so it is kept with its UI and its watch, and [mustStop] stays.
     */
    private suspend fun stopLocked() {
        val phone = phoneState.value ?: return
        mustStop = true
        try {
            phone.stop()
        } catch (e: Throwable) {
            retryLater()
            throw e
        }
        mustStop = false
        // A retry that has done this ends by itself, or goes on when what follows it fails.
        if (currentCoroutineContext()[Job] !== retrying) endRetries()
        phoneState.value = null
        watching?.cancel()
        watching = null
        val close = closeUi
        closeUi = null
        close?.close()
    }

    private companion object {
        const val PLATFORM = "fcm"

        /** The gateway's 403 and 404 (no such device, or not this secret): nothing more to remove with this secret. */
        val FINAL_STATUSES = setOf(403, 404)

        /** A removal the gateway does not confirm stops blocking after this many failed tries, or this long. */
        const val MAX_FAILURES = 5
        const val MAX_AGE_MS = 7L * 24 * 3600 * 1000

        /** See [retryLater]. */
        const val FIRST_RETRY_MS = 5_000L
        const val LONGEST_RETRY_MS = 15L * 60 * 1000
        const val MAX_RETRIES = 12
    }
}
