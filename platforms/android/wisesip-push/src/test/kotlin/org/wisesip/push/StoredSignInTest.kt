package org.wisesip.push

import org.json.JSONException
import org.junit.Assert.assertEquals
import org.junit.Test
import org.wisesip.Account
import org.wisesip.KeyExchange
import org.wisesip.MediaEncryption
import org.wisesip.Transport

/** The sign-in as JSON: a phone that a push wakes must be as it was, its encryption above all. */
class StoredSignInTest {
    private val saved =
        """{"user":"1","password":"pw","domain":"d","port":5061,"transport":"Tls","outbound_proxy":"gw:5090","device_id":"dev","secret":"s"%s}"""

    @Test
    fun aSavedAccountKeepsItsEncryption() {
        for (encryption in MediaEncryption.entries) {
            for (keys in KeyExchange.entries) {
                val signIn = StoredSignIn(
                    Account("1", "pw", "d", 5061, Transport.Tls, "gw:5090", mediaEncryption = encryption, keyExchange = keys), "dev", "s",
                )
                assertEquals(signIn, StoredSignIn.fromJson(signIn.toJson()))
            }
        }
    }

    @Test
    fun anAccountSavedBeforeEncryptionIsOffWithSdes() {
        assertEquals(
            StoredSignIn(Account("1", "pw", "d", 5061, Transport.Tls, "gw:5090"), "dev", "s"),
            StoredSignIn.fromJson(saved.format("")),
        )
    }

    /** A setting this SDK does not know must not become Off: the store then drops the sign-in. */
    @Test
    fun aSavedAccountWithAnUnknownEncryptionIsRefused() {
        for (odd in listOf(""","media_encryption":"Always"""", ""","key_exchange":"Zrtp"""", ""","media_encryption":null""")) {
            val refused = try {
                StoredSignIn.fromJson(saved.format(odd))
                false
            } catch (_: IllegalArgumentException) {
                true
            } catch (_: JSONException) {
                true
            }
            assertEquals(odd, true, refused)
        }
    }
}
