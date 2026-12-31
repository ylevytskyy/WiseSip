package org.wisesip.push

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import org.json.JSONArray
import org.json.JSONObject
import org.wisesip.Account
import org.wisesip.Ice
import org.wisesip.IceServer
import org.wisesip.KeyExchange
import org.wisesip.MediaEncryption
import org.wisesip.Transport

/**
 * What a sign-in leaves on the device: the account as the phone uses it (with the gateway as its outbound proxy), and the
 * gateway's device id and secret. No [toString] of it prints a password or a secret.
 */
internal data class StoredSignIn(val account: Account, val deviceId: String, val secret: String) {
    override fun toString(): String = "StoredSignIn(account=$account, deviceId=$deviceId)"

    fun toJson(): String = JSONObject()
        .put("user", account.user)
        .put("password", account.password)
        .put("domain", account.domain)
        .put("port", account.port)
        .put("transport", account.transport.name)
        .put("outbound_proxy", account.outboundProxy ?: JSONObject.NULL)
        .put("media_encryption", account.mediaEncryption.name)
        .put("key_exchange", account.keyExchange.name)
        .put("ice", account.ice.name)
        .put("ice_servers", JSONArray(account.iceServers.map(::jsonOf)))
        .put("follows_network_changes", account.followsNetworkChanges)
        .put("device_id", deviceId)
        .put("secret", secret)
        .toString()

    companion object {
        private fun jsonOf(server: IceServer): JSONObject = JSONObject()
            .put("kind", server.kind.name)
            .put("host", server.host)
            .put("port", server.port)
            .put("user", server.user)
            .put("password", server.password)

        private fun serverOf(json: JSONObject) = IceServer(
            IceServer.Kind.valueOf(json.getString("kind")), json.getString("host"), json.getInt("port"),
            json.getString("user"), json.getString("password"),
        )

        private fun serversOf(json: JSONArray): List<IceServer> = List(json.length()) { serverOf(json.getJSONObject(it)) }

        /** A sign-in saved before the settings of encryption, ICE or network changes existed has none of them: they are off. An unknown one throws. */
        fun fromJson(text: String): StoredSignIn {
            val json = JSONObject(text)
            return StoredSignIn(
                Account(
                    user = json.getString("user"),
                    password = json.getString("password"),
                    domain = json.getString("domain"),
                    port = json.getInt("port"),
                    transport = Transport.valueOf(json.getString("transport")),
                    outboundProxy = if (json.isNull("outbound_proxy")) null else json.getString("outbound_proxy"),
                    mediaEncryption =
                        if (json.has("media_encryption")) MediaEncryption.valueOf(json.getString("media_encryption")) else MediaEncryption.Off,
                    keyExchange = if (json.has("key_exchange")) KeyExchange.valueOf(json.getString("key_exchange")) else KeyExchange.Sdes,
                    ice = if (json.has("ice")) Ice.valueOf(json.getString("ice")) else Ice.Off,
                    iceServers = if (json.has("ice_servers")) serversOf(json.getJSONArray("ice_servers")) else emptyList(),
                    followsNetworkChanges = json.has("follows_network_changes") && json.getBoolean("follows_network_changes"),
                ),
                json.getString("device_id"),
                json.getString("secret"),
            )
        }
    }
}

/** Where the sign-in is kept between runs of the app; a test passes a fake. */
internal interface AccountStore {
    fun load(): StoredSignIn?
    fun save(value: StoredSignIn)
    fun clear()
}

/**
 * The sign-in in the app's private preferences, encrypted with an AES-256 GCM key of the Android Keystore (the key does
 * not leave the device's secure hardware or the system's key service, so a copy of the preferences, from a backup or
 * another device, cannot be read). A value that cannot be decrypted (the key is gone) is treated as no sign-in and removed.
 */
internal class KeystoreAccountStore(context: Context) : AccountStore {
    private val preferences = context.applicationContext.getSharedPreferences(FILE, Context.MODE_PRIVATE)

    override fun load(): StoredSignIn? {
        val blob = preferences.getString(KEY, null) ?: return null
        return try {
            val bytes = Base64.decode(blob, Base64.NO_WRAP)
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(TAG_BITS, bytes, 0, IV_BYTES))
            StoredSignIn.fromJson(String(cipher.doFinal(bytes, IV_BYTES, bytes.size - IV_BYTES), Charsets.UTF_8))
        } catch (_: Exception) {
            clear()
            null
        }
    }

    override fun save(value: StoredSignIn) {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, key())
        val sealed = cipher.doFinal(value.toJson().toByteArray(Charsets.UTF_8))
        val blob = Base64.encodeToString(cipher.iv + sealed, Base64.NO_WRAP)
        check(preferences.edit().putString(KEY, blob).commit()) { "the sign-in could not be written" }
    }

    @Suppress("ApplySharedPref") // commit(): a sign-out must be on disk before it returns.
    override fun clear() {
        preferences.edit().remove(KEY).commit()
    }

    private fun key(): SecretKey {
        val keyStore = KeyStore.getInstance(PROVIDER).apply { load(null) }
        (keyStore.getKey(ALIAS, null) as? SecretKey)?.let { return it }
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, PROVIDER)
        generator.init(
            KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(KEY_BITS)
                .build(),
        )
        return generator.generateKey()
    }

    private companion object {
        const val FILE = "org.wisesip.push"
        const val KEY = "sign_in"
        const val ALIAS = "org.wisesip.push.sign_in"
        const val PROVIDER = "AndroidKeyStore"
        const val TRANSFORMATION = "AES/GCM/NoPadding"
        const val KEY_BITS = 256
        const val TAG_BITS = 128
        const val IV_BYTES = 12
    }
}
