package org.wisesip.push

import com.sun.net.httpserver.HttpExchange
import com.sun.net.httpserver.HttpServer
import java.net.InetSocketAddress
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import org.wisesip.Account
import org.wisesip.PhoneError
import org.wisesip.PhoneException

/** A local server that plays the gateway: every request is recorded as "METHOD path body authorization". */
private class FakeGateway(var enrolStatus: Int = 201) {
    val requests = CopyOnWriteArrayList<String>()
    private val server = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0).apply {
        createContext("/") { exchange -> handle(exchange) }
        start()
    }
    val url: String get() = "http://localhost:${server.address.port}"

    private fun handle(exchange: HttpExchange) {
        val body = exchange.requestBody.readBytes().toString(Charsets.UTF_8)
        requests += "${exchange.requestMethod} ${exchange.requestURI.path} $body ${exchange.requestHeaders.getFirst("Authorization") ?: ""}".trim()
        val (status, answer) = when {
            exchange.requestMethod == "POST" && enrolStatus == 201 ->
                201 to """{"device_id":"dev-9","secret":"s3cret","sip_proxy":"gw.example:5090","realm":"asterisk"}"""
            exchange.requestMethod == "POST" -> enrolStatus to """{"error":"the PBX refused the credentials"}"""
            else -> 204 to ""
        }
        exchange.sendResponseHeaders(status, if (answer.isEmpty()) -1 else answer.length.toLong())
        if (answer.isNotEmpty()) exchange.responseBody.use { it.write(answer.toByteArray()) }
        exchange.close()
    }

    fun stop() = server.stop(0)
}

@OptIn(ExperimentalCoroutinesApi::class)
class GatewayClientTest {
    private val gateways = ArrayList<FakeGateway>()

    @After
    fun stopGateways() = gateways.forEach { it.stop() }

    private fun gateway(status: Int = 201) = FakeGateway(status).also { gateways += it }

    private val account = Account("1045", "pw1045", "pbx.example", 5070)

    @Test
    fun signInPostsTheAccountWithTheFcmPlatformAndStoresWhatTheGatewayReturns() = runTest {
        val gateway = gateway()
        val f = Fixture(this, signedIn = false, gatewayUrl = gateway.url)
        f.engine.setForeground(true)
        val phone = f.engine.signIn(account)

        val post = gateway.requests.single()
        assertTrue(post, post.startsWith("POST /v1/devices "))
        val json = JSONObject(post.substringAfter("POST /v1/devices "))
        assertEquals("1045", json.getString("user"))
        assertEquals("pw1045", json.getString("password"))
        assertEquals("fcm", json.getString("platform"))
        assertEquals("fake-token", json.getString("token"))

        val stored = f.store.load()!!
        assertEquals("dev-9", stored.deviceId)
        assertEquals("s3cret", stored.secret)
        assertEquals("gw.example:5090", f.accounts.single().outboundProxy)
        assertEquals("gw.example:5090", stored.account.outboundProxy)
        assertEquals("the phone is the one of the engine", phone, f.phoneState.value)
    }

    @Test
    fun aNewTokenIsOnePut() = runTest {
        val gateway = gateway()
        val f = Fixture(this, signedIn = false, gatewayUrl = gateway.url)
        f.engine.setForeground(true)
        f.engine.signIn(account)
        gateway.requests.clear()
        f.engine.onNewToken("token-2")
        waitFor { gateway.requests.size == 1 }
        val put = gateway.requests.single()
        assertTrue(put, put.startsWith("PUT /v1/devices/dev-9/token "))
        val body = JSONObject(put.substringAfter("/token "))
        assertEquals("s3cret", body.getString("secret"))
        assertEquals("token-2", body.getString("token"))
    }

    @Test
    fun signOutIsOneDeleteWithTheSecretAndAnEmptyStore() = runTest {
        val gateway = gateway()
        val f = Fixture(this, signedIn = false, gatewayUrl = gateway.url)
        f.engine.setForeground(true)
        f.engine.signIn(account)
        gateway.requests.clear()
        f.engine.signOut()
        assertEquals(listOf("DELETE /v1/devices/dev-9  Bearer s3cret"), gateway.requests.toList())
        assertNull(f.store.load())
        assertNull(f.phoneState.value)
    }

    @Test
    fun aRefusalOfTheGatewayMakesSignInThrowAndStoresNothing() = runTest {
        val gateway = gateway(status = 401)
        val f = Fixture(this, signedIn = false, gatewayUrl = gateway.url)
        f.engine.setForeground(true)
        try {
            f.engine.signIn(account)
            fail("signIn did not throw")
        } catch (e: PhoneException) {
            assertEquals(PhoneError.NotRegistered, e.error)
        }
        assertNull(f.store.load())
        assertTrue("no phone was started", f.accounts.isEmpty())
    }

    @Test
    fun theGatewayAddressMustBeHttpsExceptTheEmulatorsHostAndLocalhostInADebuggableBuild() {
        GatewayClient("https://gateway.example.com", debuggable = false)
        GatewayClient("http://10.0.2.2:28081", debuggable = true)
        GatewayClient("http://localhost:8080", debuggable = true)
        for ((url, debuggable) in listOf(
            "http://gateway.example.com" to true,
            "http://10.0.2.2:28081" to false,
            "http://localhost:8080" to false,
            "ftp://gateway.example.com" to true,
            "gateway.example.com" to true,
            "https://user:pw@gateway.example.com" to false,
        )) {
            try {
                GatewayClient(url, debuggable)
                fail("$url was accepted (debuggable $debuggable)")
            } catch (e: PhoneException) {
                assertEquals(PhoneError.InvalidArgument, e.error)
            }
        }
    }

    private suspend fun waitFor(condition: () -> Boolean) {
        repeat(100) {
            if (condition()) return
            // Real time: the gateway answers on a thread of its own.
            withContext(Dispatchers.Default) { delay(50) }
        }
        fail("the condition did not become true within 5 s")
    }
}
