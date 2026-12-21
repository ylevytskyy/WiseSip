package org.wisesip.telecom

import android.content.Context
import androidx.test.platform.app.InstrumentationRegistry
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeNoException
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.wisesip.Account
import org.wisesip.CallEndKind
import org.wisesip.MediaOptions
import org.wisesip.Phone

/**
 * Telecom on an emulator: a Synthetic phone registered on the PBX (instrumentation arguments WISESIP_TEST_SERVER and
 * WISESIP_TEST_USERS, as in the media tests) calls the echo extension 9001 with the controller on the real
 * core-telecom. When the image refuses to register the app, or to take the call, the test is skipped.
 */
class TelecomSmokeTest {
    private val arguments = InstrumentationRegistry.getArguments()
    private val context: Context = InstrumentationRegistry.getInstrumentation().targetContext

    private fun argument(name: String): String =
        arguments.getString(name)?.takeIf { it.isNotBlank() } ?: error("instrumentation argument $name is not set")

    /** The real core-telecom, counting the calls it took and finished. */
    private class Counting(private val real: SystemCalls) : SystemCalls {
        val added = CopyOnWriteArrayList<SystemCallInfo>()
        val finished = CopyOnWriteArrayList<SystemCallInfo>()

        override fun register(supportsVideo: Boolean) = real.register(supportsVideo)

        override suspend fun addCall(
            info: SystemCallInfo,
            requests: SystemCallRequests,
            session: suspend CoroutineScope.(SystemCallControl) -> Unit,
        ) {
            added += info
            real.addCall(info, requests, session)
            finished += info
        }
    }

    @Test
    fun aCallToTheEchoIsAddedToTelecomBecomesActiveAndEndsWithoutAnException() = runBlocking<Unit> {
        val server = argument("WISESIP_TEST_SERVER")
        val (user, password) = argument("WISESIP_TEST_USERS").split(',').first().let { it.substringBefore(':') to it.substringAfter(':') }
        val account = Account(user, password, server.substringBeforeLast(':'), server.substringAfterLast(':').toInt())
        val phone = Phone.register(account, MediaOptions.Synthetic)
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val errors = CopyOnWriteArrayList<String>()
        val system = Counting(CoreTelecomSystemCalls(context))
        val controller = try {
            SystemCallController(phone, system, TelecomConfig("WiseSip"), scope, log = { message, e -> errors += "$message: $e" })
        } catch (e: Exception) {
            phone.stop()
            scope.cancel()
            assumeNoException("the image refuses to register the app with Telecom", e)
            return@runBlocking
        }
        try {
            val call = phone.startCall("9001", video = true)
            withTimeout(CALL_MS) { call.awaitConnected() }
            // A refusal to add the call is the image's, not the controller's: skipped, and listed under "Not proven".
            assumeTrue("the image refuses to take the call: $errors", errors.none { "did not take" in it })
            call.hangUp()
            assertEquals(CallEndKind.LocalHangup, withTimeout(CALL_MS) { call.awaitEnded() }.kind)
            withTimeout(CALL_MS) { controller.join() }

            assertEquals("one call was added to Telecom", listOf(SystemCallInfo("9001", "9001", incoming = false, video = true)), system.added.toList())
            assertEquals("addCall returned once the call had ended", system.added.toList(), system.finished.toList())
            assertTrue("no exception from core-telecom: $errors", errors.isEmpty())
        } finally {
            controller.close()
            phone.stop()
            scope.cancel()
        }
    }

    private companion object {
        const val CALL_MS = 20_000L
    }
}
