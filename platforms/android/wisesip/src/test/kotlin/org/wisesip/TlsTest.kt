package org.wisesip

import java.io.File
import java.nio.file.Files
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test

private const val WAIT_MS = 15_000L

// The PBX's TLS port (scripts/run-pbx.sh, scripts/verify-tls.sh).
private const val TLS_PORT = 5071

/**
 * SIP over TLS against the Docker PBX. Runs only with `WISESIP_TEST_SERVER_KIND=pbx` and `WISESIP_CA_FILE`, the
 * absolute path of the PBX's generated CA (`docker/asterisk/tls/ca.pem` of the checkout that started it); phone a
 * registers at [TestServer.host] on port 5071, whose certificate names localhost, 127.0.0.1 and 10.0.2.2.
 */
class TlsTest {
    private val caFile: String? = System.getenv("WISESIP_CA_FILE")?.takeIf { it.isNotBlank() }

    @Before
    fun needsThePbxAndItsCa() {
        assumeTrue("set WISESIP_CA_FILE=<root>/docker/asterisk/tls/ca.pem", caFile != null)
        assumeTrue("set WISESIP_TEST_SERVER_KIND=pbx", System.getenv("WISESIP_TEST_SERVER_KIND") == "pbx")
    }

    private fun account(caFile: String?) =
        Account(TestServer.a.name, TestServer.a.password, TestServer.host, TLS_PORT, Transport.Tls, caFile = caFile)

    /** The first registration outcome of a phone of [account]; the phone is stopped after. */
    private fun outcomeOf(account: Account): Registration = runBlocking {
        val phone = Phone(account, MediaOptions.Custom)
        try {
            withTimeout(WAIT_MS) { phone.registration.first { it !is Registration.Registering } }
        } finally {
            phone.stop()
        }
    }

    @Test
    fun anAccountOverTlsRegistersWithThePbxsCa() {
        val outcome = outcomeOf(account(caFile))

        assertTrue("$outcome", outcome is Registration.Registered)
    }

    @Test
    fun anAccountOverTlsWithNoCaFileFailsOnTheCertificate() {
        val outcome = outcomeOf(account(null))

        assertTrue("$outcome", outcome is Registration.Failed)
        assertTrue("$outcome", "certificate" in (outcome as Registration.Failed).reason)
    }

    @Test
    fun anAccountOverTlsWithACaThatDidNotSignTheServerFailsOnTheCertificate() {
        val directory = Files.createTempDirectory("wisesip-throwaway-ca").toFile()
        try {
            val outcome = outcomeOf(account(throwawayCa(directory)))

            assertTrue("$outcome", outcome is Registration.Failed)
            assertTrue("$outcome", "certificate" in (outcome as Registration.Failed).reason)
        } finally {
            directory.deleteRecursively()
        }
    }

    /** A CA that did not sign the PBX's certificate, made with openssl in [directory]; its PEM path. */
    private fun throwawayCa(directory: File): String {
        val pem = File(directory, "ca.pem")
        val process = ProcessBuilder(
            "openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
            "-keyout", File(directory, "key.pem").path, "-out", pem.path,
            "-days", "1", "-subj", "/CN=wisesip-throwaway-ca",
        ).redirectErrorStream(true).redirectOutput(File(directory, "openssl.log")).start()
        assertTrue("openssl did not finish", process.waitFor(30, TimeUnit.SECONDS))
        assertEquals("openssl exit", 0, process.exitValue())
        return pem.path
    }
}
