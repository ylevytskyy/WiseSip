package org.wisesip.telecom

import android.app.KeyguardManager
import android.app.NotificationManager
import android.content.Context
import android.graphics.Bitmap
import android.os.Build
import android.os.PowerManager
import android.service.notification.StatusBarNotification
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.runner.lifecycle.ActivityLifecycleMonitorRegistry
import androidx.test.runner.lifecycle.Stage
import java.io.ByteArrayOutputStream
import java.io.FileInputStream
import java.io.FileOutputStream
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.withTimeoutOrNull
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.FixMethodOrder
import org.junit.runners.MethodSorters
import org.junit.Test
import org.wisesip.Account
import org.wisesip.CallEndKind
import org.wisesip.CallState
import org.wisesip.MediaOptions
import org.wisesip.Phone

/**
 * The incoming-call UI on an emulator, on the PBX (instrumentation arguments WISESIP_TEST_SERVER and WISESIP_TEST_USERS,
 * as in the Telecom smoke test): 1047 has the UI, 1045 calls it. The picture of the lock screen is written to
 * /data/local/tmp/wisesip-ui (the app's own storage goes away with the test app) and pulled to .logs/ui by
 * scripts/sdk-stages/android.sh. The tests run in the order of their names: the second one blocks the calls' channel, and
 * Android keeps a blocked channel for the app even after it is deleted, so it goes last (a fresh install clears it).
 */
@FixMethodOrder(MethodSorters.NAME_ASCENDING)
class LockScreenTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val context: Context = instrumentation.targetContext
    private val arguments = InstrumentationRegistry.getArguments()
    private val manager = context.getSystemService(NotificationManager::class.java)
    private val opened = ArrayList<AutoCloseable>()
    private val phones = ArrayList<Phone>()

    /** "true" when the device has no lock screen at all; the first test switches one on and tearDown puts it back. */
    private var lockScreenDisabled: String? = null

    /** Set once the test has allowed the full-screen intent by appops; tearDown puts the app's mode back to the default. */
    private var fullScreenIntentChanged = false

    private fun argument(name: String): String =
        arguments.getString(name)?.takeIf { it.isNotBlank() } ?: error("instrumentation argument $name is not set")

    private fun account(user: String): Account {
        val server = argument("WISESIP_TEST_SERVER")
        val password = argument("WISESIP_TEST_USERS").split(',').first { it.startsWith("$user:") }.substringAfter(':')
        return Account(user, password, server.substringBeforeLast(':'), server.substringAfterLast(':').toInt())
    }

    private suspend fun phone(user: String): Phone = Phone.register(account(user), MediaOptions.Synthetic).also { phones += it }

    private fun shell(command: String): String =
        instrumentation.uiAutomation.executeShellCommand(command).use { String(FileInputStream(it.fileDescriptor).readBytes()) }

    private suspend fun <T : Any> within(ms: Long, what: String, read: () -> T?): T {
        var found: T? = null
        try {
            withTimeout(ms) {
                while (found == null) {
                    found = read()
                    if (found == null) delay(100)
                }
            }
        } catch (e: kotlinx.coroutines.TimeoutCancellationException) {
            throw AssertionError("within ${ms / 1000} s: $what did not happen")
        }
        return found!!
    }

    private fun callNotification(): StatusBarNotification? =
        manager.activeNotifications.firstOrNull { it.packageName == context.packageName && it.notification.category == "call" }

    private fun resumed(): Boolean {
        var any = false
        instrumentation.runOnMainSync {
            any = ActivityLifecycleMonitorRegistry.getInstance().getActivitiesInStage(Stage.RESUMED).any { it is IncomingCallActivity }
        }
        return any
    }

    private fun screenshot(name: String) {
        val bitmap = instrumentation.uiAutomation.takeScreenshot()
        assertNotNull("the screenshot", bitmap)
        val png = ByteArrayOutputStream().also { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }.toByteArray()
        shell("mkdir -p $DIR").let { }
        val (out, input) = instrumentation.uiAutomation.executeShellCommandRw("dd of=$DIR/$name.png")
        FileOutputStream(input.fileDescriptor).use { it.write(png) }
        input.close()
        out.use { FileInputStream(it.fileDescriptor).readBytes() }
    }

    @Test
    fun aCallToALockedPhoneShowsTheCallNotificationAndTheIncomingScreenAndDeclineEndsTheCall() = runBlocking<Unit> {
        // The permissions of a calling app: notifications (Android 13), the full-screen intent (Android 14: a calling app has it by default, a test app does not).
        if (Build.VERSION.SDK_INT >= 33) instrumentation.uiAutomation.grantRuntimePermission(context.packageName, "android.permission.POST_NOTIFICATIONS")
        if (Build.VERSION.SDK_INT >= 34) {
            fullScreenIntentChanged = true
            shell("cmd appops set ${context.packageName} USE_FULL_SCREEN_INTENT allow")
        }
        val callee = phone("1047")
        val caller = phone("1045")
        opened += callee.enableIncomingCallUi(context, IncomingCallUiConfig(channelName = "WiseSip calls"))
        assertEquals("nothing is in the way: ${callee.incomingCallUiProblems(context)}", emptyList<IncomingCallUiProblem>(), callee.incomingCallUiProblems(context))

        // The screen off and the phone locked (a swipe lock screen, whatever the device had before).
        // The old value is kept before the change, so tearDown restores it whatever happens after this line.
        lockScreenDisabled = shell("locksettings get-disabled").trim()
        shell("locksettings set-disabled false")
        val power = context.getSystemService(PowerManager::class.java)
        val keyguard = context.getSystemService(KeyguardManager::class.java)
        if (power.isInteractive) shell("input keyevent 26")
        within(5_000, "the screen going off") { if (!power.isInteractive) true else null }
        within(5_000, "the keyguard showing") { if (keyguard.isKeyguardLocked) true else null }

        val call = caller.startCall("1047", video = true)
        val notification = within(10_000, "the call notification") { callNotification() }
        assertNotNull("the notification carries a full-screen intent", notification.notification.fullScreenIntent)
        within(10_000, "IncomingCallActivity resumed") { if (resumed()) true else null }
        // The screen turns on with the activity; the picture is taken once it has, and the transition is over.
        within(10_000, "the screen turning on") { if (power.isInteractive) true else null }
        delay(2_000)
        screenshot("android-lockscreen-incoming")

        val decline = notification.notification.actions.first { it.title.toString().equals("Decline", ignoreCase = true) }
        decline.actionIntent.send()
        // The PBX answers a decline with 603, which the Core reports to the caller as Rejected.
        assertEquals(CallEndKind.Rejected, withTimeout(10_000) { call.awaitEnded() }.kind)
        within(10_000, "the notification removed") { if (callNotification() == null) true else null }
        assertTrue("the caller's call is over", call.state.value is CallState.Ended)
    }

    @Test
    fun withTheCallsChannelSwitchedOffTheProblemIsNamedAndACallDoesNotCrash() = runBlocking<Unit> {
        assumeTrue("notifications are a runtime permission from Android 13", Build.VERSION.SDK_INT >= 33)
        // The user has switched the calls' channel off (a block of the whole app cannot be set from a test: a revoked
        // permission kills the test process). A channel cannot be raised from the app once it exists.
        manager.createNotificationChannel(android.app.NotificationChannel(CHANNEL_ID, "WiseSip calls", NotificationManager.IMPORTANCE_NONE))
        val callee = phone("1047")
        val caller = phone("1045")
        opened += callee.enableIncomingCallUi(context)
        assertTrue(
            "NotificationsNotAllowed is named: ${callee.incomingCallUiProblems(context)}",
            IncomingCallUiProblem.NotificationsNotAllowed in callee.incomingCallUiProblems(context),
        )
        val call = caller.startCall("1047", video = false)
        val ringing = within(10_000, "the call ringing on the phone with the UI") { callee.incomingCall.value }
        delay(1_000)
        assertEquals("the call still rings", CallState.Incoming, ringing.state.value)
        call.hangUp()
        withTimeout(10_000) { ringing.awaitEnded() }
    }

    /** One step of tearDown: whatever it throws, the next step still runs. */
    private fun step(what: String, action: () -> Unit) {
        try {
            action()
        } catch (e: Exception) {
            android.util.Log.w("WiseSipTelecom", "LockScreenTest tearDown: $what failed", e)
        }
    }

    // The device settings come back first, each step on its own and none of them waits for a phone; the phones are stopped last,
    // each within a few seconds (Phone.close() asks the Core to stop without waiting).
    @After
    fun tearDown() {
        lockScreenDisabled?.takeIf { it == "true" || it == "false" }?.let { step("locksettings restore") { shell("locksettings set-disabled $it") } }
        if (fullScreenIntentChanged) step("appops restore") { shell("cmd appops set ${context.packageName} USE_FULL_SCREEN_INTENT default") }
        // The screen is left on for the tests that follow.
        step("screen on") { shell("input keyevent 224") }
        step("dismiss keyguard") { shell("wm dismiss-keyguard") }
        step("cancel notifications") { manager.cancelAll() }
        for (ui in opened) step("close the incoming call UI") { ui.close() }
        for (phone in phones) {
            step("stop a phone") {
                val stopped = runBlocking { withTimeoutOrNull(STOP_MS) { phone.stop() } }
                if (stopped == null) phone.close()
            }
        }
    }

    private companion object {
        const val DIR = "/data/local/tmp/wisesip-ui"
        const val STOP_MS = 5_000L
    }
}
