package org.wisesip.sample

import android.Manifest
import android.os.Build
import android.os.Bundle
import android.util.Base64
import android.util.Log
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts.RequestMultiplePermissions
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.material3.Button
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.unit.dp
import java.io.File
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull
import org.wisesip.Account
import org.wisesip.AccountEvent
import org.wisesip.Accounts
import org.wisesip.Call
import org.wisesip.CallState
import org.wisesip.Ice
import org.wisesip.IceServer
import org.wisesip.KeyExchange
import org.wisesip.MediaEncryption
import org.wisesip.MediaOptions
import org.wisesip.Phone
import org.wisesip.PhoneException
import org.wisesip.Registration
import org.wisesip.Transport
import org.wisesip.push.PushCalls
import org.wisesip.telecom.IncomingCallUiConfig
import org.wisesip.telecom.TelecomConfig
import org.wisesip.telecom.enableIncomingCallUi
import org.wisesip.telecom.enableTelecom
import org.wisesip.ui.CallScreen
import org.wisesip.ui.IncomingCallScreen

/**
 * Extras: user, password, server, port, transport (tls, else UDP), ca_pem, media_encryption (off, optional, required),
 * key_exchange (sdes, dtls), ice (off, on, relayOnly), turn_host, turn_port, turn_user, turn_password (a TURN server over UDP), follow_network, synthetic, auto_call, auto_answer, no_telecom, gateway. Log tag WiseSipQuickstart.
 * With gateway=<url> the phone is the one of PushCalls (it rings when the app is closed); that needs the google-services.json
 * of a Firebase project in platforms/android/sample, and without it a log line says push is off and the sample runs as before.
 *
 * Multi mode: accounts=1161:test1161,1162:test1162 (two or more; each entry split at its first ":") holds all of them on one
 * [Accounts] (server, port, transport, ca_pem and the encryption and ICE extras apply to each; no Telecom, no gateway; every incoming call is answered). Further
 * extras: tone_hz (the Bridge's microphone tone, default 1000), merge_after_ms, split (a user), split_after_ms,
 * hangup_after_ms (all counted from the moment every account has an active call), exit_when_done=true. It prints, through
 * Log.i with the tag WiseSipQuickstart, the lines of "wisesip conference": CONFERENCE <unix_ms> registered|call|leg|merged|split|hanging-up|ended-early.
 */
class MainActivity : ComponentActivity() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val audioFrames = AtomicInteger()
    private val closers = ArrayList<AutoCloseable>()
    private var phone: Phone? = null
    private var multi: Accounts? = null
    private var status by mutableStateOf("Registering...")
    private var state = ""
    private var counted = -1L
    private val ask = registerForActivityResult(RequestMultiplePermissions()) { }

    private fun extra(name: String): String? = intent.getStringExtra(name)
    private fun flag(name: String) = extra(name) == "true"
    private fun report(now: String) {
        if (now != state) { state = now; Log.i(TAG, "QUICKSTART_STATE $now") }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val asked = mutableListOf(Manifest.permission.RECORD_AUDIO, Manifest.permission.CAMERA)
        if (Build.VERSION.SDK_INT >= 33 && !flag("no_telecom")) asked += Manifest.permission.POST_NOTIFICATIONS
        ask.launch(asked.toTypedArray())
        setContentView(ComposeView(this).apply { setContent { Root() } })
        scope.launch { run() }
    }

    /** True when the build holds the resources the google-services plugin writes from a google-services.json. */
    private fun pushIsOn() = resources.getIdentifier("google_app_id", "string", packageName) != 0

    /** The accounts of the accounts extra: "user:password,user:password"; empty when it is absent or malformed. */
    private fun multiAccounts(): List<Account> {
        return (extra("accounts") ?: return emptyList()).split(',').filter { it.isNotBlank() }.map {
            val at = it.indexOf(':')
            if (at <= 0) return emptyList()
            account(it.substring(0, at), it.substring(at + 1))
        }
    }

    /**
     * An account with the server, the encryption and the ICE of the extras. A setting the SDK does not know stops the app: it must not become a plain
     * call, or a direct one.
     * ca_pem is base64 (the app cannot read the Mac's files; a CA certificate is public).
     */
    private fun account(user: String = extra("user") ?: "", password: String = extra("password") ?: ""): Account {
        val ca = extra("ca_pem")?.let { pem -> File(cacheDir, "ca.pem").apply { writeBytes(Base64.decode(pem, Base64.DEFAULT)) }.path }
        return Account(
            user, password, extra("server") ?: "10.0.2.2", extra("port")?.toIntOrNull() ?: 5060,
            if (extra("transport") == "tls") Transport.Tls else Transport.Udp, caFile = ca,
            mediaEncryption = extra("media_encryption")?.let { name -> MediaEncryption.entries.first { it.name.lowercase() == name } } ?: MediaEncryption.Off,
            keyExchange = extra("key_exchange")?.let { name -> KeyExchange.entries.first { it.name.lowercase() == name } } ?: KeyExchange.Sdes,
            ice = extra("ice")?.let { name -> Ice.entries.first { it.name.equals(name, ignoreCase = true) } } ?: Ice.Off,
            iceServers = listOfNotNull(
                extra("turn_host")?.let {
                    IceServer(IceServer.Kind.TurnUdp, it, extra("turn_port")?.toInt() ?: 0, extra("turn_user") ?: "", extra("turn_password") ?: "")
                },
            ),
            followsNetworkChanges = flag("follow_network"),
        )
    }

    private fun say(what: String, at: Long = System.currentTimeMillis()) = Log.i(TAG, "CONFERENCE $at $what")

    /**
     * Several accounts on one [Accounts]: every incoming call is answered; once every account has an active call the timetable
     * (merge, split, hang-up) runs; then the accounts stop and QUICKSTART_MULTI done is logged.
     */
    private suspend fun runMulti(specs: List<Account>) {
        val accounts = try {
            Accounts(if (flag("synthetic")) MediaOptions.Synthetic else MediaOptions.Automatic, applicationContext, extra("tone_hz")?.toIntOrNull() ?: 1000)
        } catch (e: PhoneException) {
            status = "Could not start"
            Log.e(TAG, "QUICKSTART_ERROR ${e.error}")
            return
        }
        multi = accounts
        val calls = HashMap<String, Call>()
        val active = HashSet<String>()
        val allActive = CompletableDeferred<Unit>()
        var hangingUp = false
        var failed = false
        // The Bridge reports a leg's mode on its own thread, so a mode line can come before the event of the call that caused
        // it ("leg 1161 held" before "call 1162 active"). The contract of "wisesip conference" is the event first: mode lines wait
        // for the next call event (or 250 ms) and keep the time they were seen at.
        val modeLines = ArrayList<Pair<Long, String>>()
        val flushModes = { modeLines.forEach { (at, line) -> say(line, at) }; modeLines.clear() }
        var saidHangingUp = false
        // The judge ends the last phase at the "hanging-up" line: it comes once, before the first hang-up.
        val hangUpAll = { if (!saidHangingUp) { saidHangingUp = true; say("hanging-up") }; calls.values.forEach { try { it.hangUp() } catch (e: PhoneException) { Log.w(TAG, "QUICKSTART_ERROR hangup ${e.error}") } } }
        // Subscribed before any account is added: the events flow keeps nothing for a late collector.
        scope.launch(start = CoroutineStart.UNDISPATCHED) {
            accounts.events.collect { event ->
                val user = event.account.user
                when (event) {
                    is AccountEvent.RegistrationChanged -> when (val r = event.registration) {
                        is Registration.Registered -> say("registered $user")
                        is Registration.Failed -> { say("registration failed $user ${r.reason}"); failed = true; hangingUp = true; hangUpAll(); allActive.complete(Unit) }
                        is Registration.Lost -> { say("registration failed $user ${r.reason}"); failed = true; hangingUp = true; hangUpAll(); allActive.complete(Unit) }
                        else -> {}
                    }
                    is AccountEvent.Incoming -> {
                        calls[user] = event.call
                        try { event.call.answer(false) } catch (e: PhoneException) { Log.w(TAG, "QUICKSTART_ERROR answer ${e.error}") }
                    }
                    is AccountEvent.CallChanged -> {
                        calls[user] = event.call
                        when (event.call.state.value) {
                            CallState.Active -> if (active.add(user)) {
                                say("call $user active")
                                if (active.size == specs.size) allActive.complete(Unit)
                            }
                            is CallState.Ended -> {
                                val early = active.remove(user) && !hangingUp
                                say("call $user ended")
                                if (early) {
                                    say("ended-early $user")
                                    failed = true
                                    hangingUp = true
                                    hangUpAll()
                                }
                            }
                            else -> {}
                        }
                    }
                    is AccountEvent.ModeChanged -> {
                        modeLines += System.currentTimeMillis() to "leg $user ${event.mode.name.lowercase()}"
                        scope.launch { delay(250); flushModes() }
                    }
                    is AccountEvent.Message -> {}
                }
                // The line of a call event is printed first, then the mode lines that were waiting for it.
                if (event is AccountEvent.CallChanged || event is AccountEvent.Incoming) flushModes()
            }
        }
        for (spec in specs) {
            try {
                accounts.add(spec)
            } catch (e: PhoneException) {
                status = "Could not register"
                Log.e(TAG, "QUICKSTART_ERROR ${e.error}")
                return
            }
        }
        status = "Registered as ${specs.joinToString { it.user }}"
        if (withTimeoutOrNull(120_000) { allActive.await() } == null) {
            say("calls did not all become active")
            failed = true
            hangingUp = true
            hangUpAll()
        } else if (!failed) {
            val steps = ArrayList<Pair<Long, String>>()
            extra("merge_after_ms")?.toLongOrNull()?.let { steps += it to "merge" }
            val splitUser = extra("split")
            extra("split_after_ms")?.toLongOrNull()?.let { at -> if (splitUser != null) steps += at to "split" }
            steps += (extra("hangup_after_ms")?.toLongOrNull() ?: 12_000L) to "hangup"
            steps.sortBy { it.first }
            val t0 = System.currentTimeMillis()
            for ((at, step) in steps) {
                delay((t0 + at - System.currentTimeMillis()).coerceAtLeast(0))
                if (hangingUp) break
                try {
                    when (step) {
                        "merge" -> { accounts.merge(specs.mapNotNull { calls[it.user] }); say("merged") }
                        "split" -> { calls[splitUser]?.let { accounts.split(it) }; say("split $splitUser") }
                        else -> { hangingUp = true; hangUpAll() }
                    }
                } catch (e: PhoneException) {
                    say("$step failed ${e.error}")
                    failed = true
                    hangingUp = true
                    hangUpAll()
                    break
                }
            }
        }
        // The hang-up is asked for; the calls get 5 s to end before the accounts stop.
        withTimeoutOrNull(5_000) { while (calls.values.any { it.state.value !is CallState.Ended }) delay(100) }
        try { accounts.stop() } catch (e: Exception) { Log.w(TAG, "QUICKSTART_ERROR stop $e"); failed = true }
        Log.i(TAG, "QUICKSTART_MULTI done${if (failed) " failed" else ""}")
        if (flag("exit_when_done")) finish()
    }

    private suspend fun run() {
        val specs = multiAccounts()
        if (specs.size >= 2) return runMulti(specs)
        val account = account()
        extra("gateway")?.let { gateway ->
            if (pushIsOn()) return runWithGateway(gateway, account)
            Log.w(TAG, "QUICKSTART_PUSH off: this build has no google-services.json, so the gateway $gateway is not used")
        }
        val p = try {
            Phone.register(account, if (flag("synthetic")) MediaOptions.Synthetic else MediaOptions.Automatic, applicationContext)
        } catch (e: PhoneException) {
            status = "Could not register"
            Log.e(TAG, "QUICKSTART_ERROR ${e.error}")
            return
        }
        p.onAudio = { samples, _ -> if (samples.any { it.toInt() != 0 }) audioFrames.incrementAndGet() }
        if (!flag("no_telecom")) {
            try {
                closers += p.enableTelecom(this, TelecomConfig("WiseSip"))
                closers += p.enableIncomingCallUi(this, IncomingCallUiConfig(contentActivity = MainActivity::class.java))
            } catch (e: Exception) {
                Log.w(TAG, "QUICKSTART_ERROR telecom: $e")
            }
        }
        phone = p
        status = "Registered as ${account.user}"
        scope.launch {
            // The state, not `incomingCalls`: a call may ring before this starts, and that flow keeps none.
            p.incomingCall.filterNotNull().collect { call ->
                report("incoming")
                if (flag("auto_answer")) try { call.answer() } catch (e: PhoneException) { Log.w(TAG, "QUICKSTART_ERROR answer ${e.error}") }
            }
        }
        extra("auto_call")?.let { target ->
            delay(2_000)
            try { p.startCall(target) } catch (e: PhoneException) { status = "${e.error}" }
        }
        while (true) {
            delay(1_000)
            tick(p)
        }
    }

    /** The push way: PushCalls signs in at the gateway (unless an earlier launch's sign-in is kept) and owns the phone. */
    private suspend fun runWithGateway(gateway: String, account: Account) {
        PushCalls.install(applicationContext, gateway)
        try {
            val kept = withTimeoutOrNull(3_000) { PushCalls.phone.filterNotNull().first() }
            if (kept == null) {
                PushCalls.signIn(account)
                Log.i(TAG, "QUICKSTART_SIGNED_IN")
            }
        } catch (e: PhoneException) {
            status = "Could not sign in"
            Log.e(TAG, "QUICKSTART_ERROR ${e.error}")
            return
        } catch (e: Exception) {
            status = "Could not sign in"
            Log.e(TAG, "QUICKSTART_ERROR $e")
            return
        }
        var bound: Phone? = null
        var started = false
        while (true) {
            delay(1_000)
            val p = PushCalls.phone.value ?: continue
            if (p !== bound) {
                bound = p
                phone = p
                p.onAudio = { samples, _ -> if (samples.any { it.toInt() != 0 }) audioFrames.incrementAndGet() }
                status = "Registered as ${account.user}"
                Log.i(TAG, "QUICKSTART_REGISTERED")
                scope.launch {
                    p.incomingCall.filterNotNull().collect { call ->
                        report("incoming")
                        if (flag("auto_answer")) try { call.answer() } catch (e: PhoneException) { Log.w(TAG, "QUICKSTART_ERROR answer ${e.error}") }
                    }
                }
            }
            val target = extra("auto_call")
            if (target != null && !started) {
                started = true
                try { p.startCall(target) } catch (e: PhoneException) { status = "${e.error}" }
            }
            tick(p)
        }
    }

    private suspend fun tick(p: Phone) {
        val call = p.activeCall.value
        report(if (call == null) (if (p.incomingCall.value == null) "idle" else "incoming") else if (call.state.value == org.wisesip.CallState.Active) "active" else "calling")
        if (call != null && call.id != counted) { counted = call.id; audioFrames.set(0) }
        if (call?.state?.value == org.wisesip.CallState.Active) {
            Log.i(TAG, "QUICKSTART_CALL decoded=${call.stats()?.videoFramesDecoded ?: 0} audio_frames=${audioFrames.get()}")
        }
    }

    @Composable
    private fun Root() {
        var target by remember { mutableStateOf(extra("auto_call") ?: "") }
        val p = phone
        Box(Modifier.fillMaxSize()) {
            Column(Modifier.safeDrawingPadding().padding(24.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(status)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedTextField(target, { target = it }, label = { Text("Number to call") })
                    Button({ try { p?.startCall(target) } catch (e: PhoneException) { status = "${e.error}" } }, enabled = p != null) { Text("Call") }
                }
            }
            if (p != null) {
                val active by p.activeCall.collectAsState()
                val incoming by p.incomingCall.collectAsState()
                active?.let { CallScreen(it, p) }
                incoming?.let { IncomingCallScreen(it) }
            }
        }
    }

    override fun onDestroy() {
        scope.cancel()
        closers.forEach { it.close() }
        // With the gateway the phone is PushCalls': it is stopped when the app goes to the background, not here.
        multi?.let { stopping { it.stop() } }
        phone?.takeIf { extra("gateway") == null || !pushIsOn() }?.let { stopping { it.stop() } }
        Log.i(TAG, "QUICKSTART_STOPPED")
        super.onDestroy()
    }

    private fun stopping(stop: suspend () -> Unit) {
        try {
            runBlocking { withTimeoutOrNull(3_000) { stop() } }
        } catch (e: Exception) {
            Log.w(TAG, "QUICKSTART_ERROR stop $e")
        }
    }

    private companion object {
        const val TAG = "WiseSipQuickstart"
    }
}
