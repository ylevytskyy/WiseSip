package org.wisesip.push

import java.io.IOException
import java.net.HttpURLConnection
import java.net.URI
import java.net.URLEncoder
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.wisesip.Account
import org.wisesip.PhoneError
import org.wisesip.PhoneException

/** What the gateway answers to an enrolment (`POST /v1/devices`, 201). */
internal data class Enrolled(val deviceId: String, val secret: String, val sipProxy: String, val realm: String) {
    override fun toString(): String = "Enrolled(deviceId=$deviceId, sipProxy=$sipProxy, realm=$realm)"
}

/** The gateway answered [status] where it should have answered something else. */
internal class GatewayStatusException(val status: Int, what: String) : IOException("the gateway answered $status to $what")

/**
 * The enrolment API of the Push Gateway (`docker/gateway/README.md`) on `HttpURLConnection`. The gateway's address must be
 * HTTPS; a debuggable build may also use plain HTTP to `10.0.2.2` (the emulator's name for its host) and `localhost`.
 * Any other address is refused when the client is made, with [PhoneError.InvalidArgument].
 */
internal class GatewayClient(
    gatewayUrl: String,
    debuggable: Boolean,
    private val io: CoroutineDispatcher = Dispatchers.IO,
) {
    private val base: String = checkedBase(gatewayUrl, debuggable)

    /** Registers the user at the PBX through the gateway. 401: the PBX refused the credentials ([PhoneError.NotRegistered]). */
    suspend fun enrol(account: Account, platform: String, token: String): Enrolled {
        val body = JSONObject()
            .put("user", account.user)
            .put("password", account.password)
            .put("platform", platform)
            .put("token", token)
            .put("sandbox", false)
            .toString()
        val (status, answer) = send("POST", "$base/v1/devices", body, null)
        when (status) {
            201 -> Unit
            400 -> throw PhoneException(PhoneError.InvalidArgument)
            401 -> throw PhoneException(PhoneError.NotRegistered)
            else -> throw GatewayStatusException(status, "the enrolment")
        }
        val json = JSONObject(answer)
        return Enrolled(
            json.getString("device_id"), json.getString("secret"), json.getString("sip_proxy"), json.optString("realm"),
        )
    }

    /** Tells the gateway the device's new push token (204). */
    suspend fun updateToken(deviceId: String, secret: String, token: String) {
        val body = JSONObject().put("secret", secret).put("token", token).toString()
        val (status, _) = send("PUT", "$base/v1/devices/${encode(deviceId)}/token", body, null)
        if (status != 204) throw GatewayStatusException(status, "the new token")
    }

    /** Removes the device at the gateway, which unregisters the user at the PBX (204). */
    suspend fun delete(deviceId: String, secret: String) {
        val (status, _) = send("DELETE", "$base/v1/devices/${encode(deviceId)}", null, secret)
        if (status != 204) throw GatewayStatusException(status, "the removal")
    }

    private suspend fun send(method: String, url: String, body: String?, bearer: String?): Pair<Int, String> =
        withContext(io) {
            val connection = URI(url).toURL().openConnection() as HttpURLConnection
            try {
                connection.requestMethod = method
                connection.connectTimeout = CONNECT_MS
                // The gateway waits up to 10 s for the PBX; a little more than that.
                connection.readTimeout = READ_MS
                connection.instanceFollowRedirects = false
                bearer?.let { connection.setRequestProperty("Authorization", "Bearer $it") }
                if (body != null) {
                    connection.doOutput = true
                    connection.setRequestProperty("Content-Type", "application/json")
                    connection.outputStream.use { it.write(body.toByteArray(Charsets.UTF_8)) }
                }
                val status = connection.responseCode
                val stream = if (status >= HTTP_ERROR) connection.errorStream else connection.inputStream
                status to (stream?.use { String(it.readBytes(), Charsets.UTF_8) } ?: "")
            } finally {
                connection.disconnect()
            }
        }

    private companion object {
        const val CONNECT_MS = 10_000
        const val READ_MS = 20_000
        const val HTTP_ERROR = 400

        fun encode(segment: String): String = URLEncoder.encode(segment, "UTF-8").replace("+", "%20")

        /** The address without a trailing slash; [PhoneException] ([PhoneError.InvalidArgument]) when it may not be used. */
        fun checkedBase(gatewayUrl: String, debuggable: Boolean): String {
            val uri = try {
                URI(gatewayUrl.trim())
            } catch (_: Exception) {
                throw PhoneException(PhoneError.InvalidArgument)
            }
            val host = uri.host ?: throw PhoneException(PhoneError.InvalidArgument)
            val allowed = when (uri.scheme?.lowercase()) {
                "https" -> true
                "http" -> debuggable && (host == "10.0.2.2" || host == "localhost")
                else -> false
            }
            if (!allowed || uri.rawUserInfo != null) throw PhoneException(PhoneError.InvalidArgument)
            return gatewayUrl.trim().trimEnd('/')
        }
    }
}
