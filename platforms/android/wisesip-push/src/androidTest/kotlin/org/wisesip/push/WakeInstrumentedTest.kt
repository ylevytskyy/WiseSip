package org.wisesip.push

import android.app.NotificationManager
import android.content.Context
import android.os.Build
import android.service.notification.StatusBarNotification
import android.util.Log
import androidx.test.platform.app.InstrumentationRegistry
import java.net.HttpURLConnection
import java.net.URL
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.wisesip.Account
import org.wisesip.CallState
import org.wisesip.MediaOptions
import org.wisesip.Phone
import org.wisesip.Registration
import org.wisesip.telecom.IncomingCallUiConfig

/**
 * The wake-up on an emulator, through the real gateway of the compose project (scripts/sdk-stages/android.sh starts it and a
 * webhook that records the pushes, and calls 1045 from the host once this test logs PUSH_TEST_READY). The test app signs in
 * as 1045 (the push token is a fixed one: there is no google-services.json), keeps the sign-in in the Keystore store, lets the
 * phone go away as an app in the background does, and hands the webhook's push to the coordinator as the Firebase service would.
 * Instrumentation arguments: WISESIP_GATEWAY_URL, WISESIP_PUSH_HOOK (the webhook's /pushes), WISESIP_TEST_SERVER, WISESIP_TEST_USERS.
 */
class WakeInstrumentedTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val context: Context = instrumentation.targetContext
    private val arguments = InstrumentationRegistry.getArguments()
    private val manager = context.getSystemService(NotificationManager::class.java)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private var engine: PushEngine? = null

    private fun argument(name: String): String =
        arguments.getString(name)?.takeIf { it.isNotBlank() } ?: error("instrumentation argument $name is not set")

    private suspend fun <T : Any> within(ms: Long, what: String, detail: () -> String = { "" }, read: suspend () -> T?): T {
        var found: T? = null
        try {
            withTimeout(ms) {
                while (found == null) {
                    found = read()
                    if (found == null) delay(100)
                }
            }
        } catch (e: kotlinx.coroutines.TimeoutCancellationException) {
            throw AssertionError("within ${ms / 1000} s: $what did not happen ${detail()}")
        }
        return found!!
    }

    /** The lines the webhook has recorded so far. */
    private suspend fun pushes(): List<String> = withContext(Dispatchers.IO) {
        val connection = URL(argument("WISESIP_PUSH_HOOK")).openConnection() as HttpURLConnection
        try {
            connection.inputStream.use { String(it.readBytes()) }.lines().filter { it.isNotBlank() }
        } finally {
            connection.disconnect()
        }
    }

    /** The incoming-call notification of :wisesip-telecom: a call notification with two actions, Decline and then Answer (labelled "Video" by the system for a video call); the "connecting call" one has none. */
    private fun incomingNotification(): StatusBarNotification? = manager.activeNotifications.firstOrNull { shown ->
        shown.packageName == context.packageName && shown.notification.category == "call" &&
            shown.notification.actions?.size == 2
    }

    private fun describeNotifications(): String = manager.activeNotifications.filter { it.packageName == context.packageName }.joinToString {
        "id=${it.id} category=${it.notification.category} actions=${it.notification.actions?.map { a -> a.title.toString() }}"
    }

    @After
    fun tearDown() = runBlocking {
        engine?.let { try { it.signOut() } catch (_: Exception) { } }
        scope.cancel()
    }

    @Test
    fun aPushForASleepingAppRingsAndTheAnsweredCallReachesThirtyPictures() = runBlocking<Unit> {
        if (Build.VERSION.SDK_INT >= 33) {
            instrumentation.uiAutomation.grantRuntimePermission(context.packageName, "android.permission.POST_NOTIFICATIONS")
        }
        if (Build.VERSION.SDK_INT >= 34) {
            instrumentation.uiAutomation.executeShellCommand("cmd appops set ${context.packageName} USE_FULL_SCREEN_INTENT allow").close()
        }
        val ui = IncomingCallUiConfig(channelName = "WiseSip calls")
        val store = KeystoreAccountStore(context)
        store.clear()
        val phoneState = MutableStateFlow<Phone?>(null)
        val server = argument("WISESIP_TEST_SERVER")
        val password = argument("WISESIP_TEST_USERS").split(',').first { it.startsWith("1045:") }.substringAfter(':')
        val made = PushEngine(
            gateway = GatewayClient(argument("WISESIP_GATEWAY_URL"), debuggable = true),
            store = store,
            // No google-services.json here: a fixed token, the way a test or an app without Firebase passes one.
            tokens = { "emulator-token-1045" },
            phones = SystemPhoneFactory(context) { MediaOptions.Synthetic },
            ui = SystemIncomingUi(context, ui),
            phoneState = phoneState,
            scope = scope,
        )
        engine = made
        PushCalls.useForTest(made, WakeCoordinator(made, SystemConnectingService(context, ui), scope))

        // Signed in through the gateway: the phone registers there.
        made.setForeground(true)
        val phone = made.signIn(Account("1045", password, server.substringBeforeLast(':'), server.substringAfterLast(':').toInt()))
        assertTrue("registered at the gateway", phone.registration.value is Registration.Registered)

        // The sign-in is in the Keystore store and a second store object (a new start of the app) reads it back, encrypted at rest.
        val stored = KeystoreAccountStore(context).load() ?: throw AssertionError("the stored sign-in is not there")
        assertEquals("1045", stored.account.user)
        assertEquals(password, stored.account.password)
        assertNotNull("the gateway is the outbound proxy", stored.account.outboundProxy)
        val raw = context.getSharedPreferences("org.wisesip.push", Context.MODE_PRIVATE).getString("sign_in", "") ?: ""
        assertTrue("the preferences hold no clear password", raw.isNotEmpty() && !raw.contains(password))

        // The app goes to the background with no call: its phone unregisters, and the gateway will push.
        made.setForeground(false)
        within(10_000, "the phone going away") { if (phoneState.value == null) true else null }
        delay(1_000)
        Log.i(TAG, "PUSH_TEST_READY")

        // The host calls 1045; the gateway pushes to the webhook; the test hands that push to the coordinator.
        val line = within(30_000, "the push at the webhook") { pushes().firstOrNull() }
        val payload = JSONObject(line)
        assertEquals("fcm", payload.getString("platform"))
        assertEquals("emulator-token-1045", payload.getString("token"))
        val data = listOf("call_id", "caller", "caller_name", "video").associateWith { payload.get(it).toString() }
        val push = WakePush.parse(data) ?: throw AssertionError("the push at the webhook is not the gateway's: $line")
        val handedAt = System.nanoTime()
        assertTrue(PushCalls.wake(push))

        // Within 15 s the incoming-call notification of :wisesip-telecom is up, and answering it gives a call with pictures.
        val notification = within(15_000, "the incoming-call notification", { "(active: ${describeNotifications()})" }) { incomingNotification() }
        Log.i(TAG, "PUSH_TEST_RINGING after ${(System.nanoTime() - handedAt) / 1_000_000} ms")
        val woken = phoneState.value ?: throw AssertionError("the phone was not started by the push")
        val answer = notification.notification.actions.last()
        answer.actionIntent.send()
        val call = within(10_000, "the call becoming active") { woken.activeCall.value?.takeIf { it.state.value == CallState.Active } }
        assertEquals("the call is the pushed one", push.callId, call.sipCallId)
        val decoded = within(30_000, "30 pictures") { call.stats()?.videoFramesDecoded?.takeIf { it >= 30 } }
        Log.i(TAG, "PUSH_TEST_CALL decoded=$decoded")
        call.hangUp()

        // Signing out removes the stored sign-in.
        made.signOut()
        engine = null
        assertNull(KeystoreAccountStore(context).load())
    }

    private companion object {
        const val TAG = "WiseSipPushTest"
    }
}
