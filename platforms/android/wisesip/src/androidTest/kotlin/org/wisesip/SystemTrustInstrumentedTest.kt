package org.wisesip

import android.content.Context
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import java.util.Base64
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Whom a phone in an app trusts over TLS. Run by scripts/verify-mobile-tls.sh, which starts a registrar whose
 * certificate comes from a CA of its own and names it in the instrumentation arguments WISESIP_PRIVATE_TLS_PORT and
 * WISESIP_PRIVATE_TLS_CA (the CA's PEM file in base64). Needs the internet: the public server is a web server, so a
 * phone that trusts its certificate gets as far as asking it to register, and no answer.
 */
class SystemTrustInstrumentedTest {
    private val arguments = InstrumentationRegistry.getArguments()
    private val context: Context = InstrumentationRegistry.getInstrumentation().targetContext

    private fun argument(name: String): String =
        arguments.getString(name)?.takeIf { it.isNotBlank() } ?: error("instrumentation argument $name is not set")

    private fun privateCa(): String = File(context.cacheDir, "private-ca.pem").apply {
        writeBytes(Base64.getDecoder().decode(argument("WISESIP_PRIVATE_TLS_CA")))
    }.path

    /** The first registration outcome of a phone at the server; the phone is stopped after. */
    private fun outcomeAt(host: String, port: Int, caFile: String?): Registration = runBlocking {
        val phone = Phone(Account("1001", "none", host, port, Transport.Tls, caFile = caFile), MediaOptions.Custom)
        try {
            withTimeout(WAIT_MS) { phone.registration.first { it !is Registration.Registering } }
        } finally {
            phone.stop()
        }
    }

    private fun atThePrivateServer(caFile: String?) =
        outcomeAt("10.0.2.2", argument("WISESIP_PRIVATE_TLS_PORT").toInt(), caFile)

    private fun assertTrusted(outcome: Registration) {
        assertTrue("$outcome", outcome is Registration.Failed)
        // Every failure up to the end of the handshake begins so.
        assertFalse("$outcome", (outcome as Registration.Failed).reason.startsWith("cannot reach the server"))
    }

    @Test
    fun aServerWithAPublicCertificateIsTrustedWithoutACaFile() = assertTrusted(outcomeAt(PUBLIC_HOST, 443, null))

    @Test
    fun aServerWithAPublicCertificateIsTrustedBesideACaFile() =
        assertTrusted(outcomeAt(PUBLIC_HOST, 443, privateCa()))

    @Test
    fun aServerWithAPrivateCaIsRefusedWithoutItsCaFile() {
        val outcome = atThePrivateServer(null)

        assertTrue("$outcome", outcome is Registration.Failed)
        assertTrue("$outcome", "unknown issuer" in (outcome as Registration.Failed).reason)
    }

    @Test
    fun aServerWithAPrivateCaIsTrustedWithItsCaFile() {
        val outcome = atThePrivateServer(privateCa())

        assertEquals("$outcome", Registration.Registered::class, outcome::class)
    }

    private companion object {
        const val PUBLIC_HOST = "www.iana.org"
        const val WAIT_MS = 45_000L
    }
}
