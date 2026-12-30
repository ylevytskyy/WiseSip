package org.wisesip.push

import org.json.JSONException
import org.junit.Assert.assertEquals
import org.junit.Test
import org.wisesip.Account
import org.wisesip.Ice
import org.wisesip.IceServer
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

    @Test
    fun aSavedAccountKeepsIceAndEveryServer() {
        val servers = IceServer.Kind.entries.mapIndexed { index, kind ->
            if (kind == IceServer.Kind.Stun) IceServer(kind, "stun.test") else IceServer(kind, "2001:db8::$index", 3000 + index, "user$index", "word$index")
        }
        for (ice in Ice.entries) {
            val signIn = StoredSignIn(Account("1", "pw", "d", ice = ice, iceServers = servers), "dev", "s")
            assertEquals(signIn, StoredSignIn.fromJson(signIn.toJson()))
        }
    }

    @Test
    fun aSavedAccountKeepsWhetherItFollowsTheNetwork() {
        for (follows in listOf(true, false)) {
            val signIn = StoredSignIn(Account("1", "pw", "d", followsNetworkChanges = follows), "dev", "s")
            assertEquals(signIn, StoredSignIn.fromJson(signIn.toJson()))
        }
        assertEquals(false, StoredSignIn.fromJson(saved.format("")).account.followsNetworkChanges)
    }

    @Test
    fun anAccountSavedBeforeIceIsOffWithoutServers() {
        val account = StoredSignIn.fromJson(saved.format("")).account
        assertEquals(Ice.Off, account.ice)
        assertEquals(emptyList<IceServer>(), account.iceServers)
    }

    /** As with the encryption: neither the setting nor a server may be lost in silence. */
    @Test
    fun aSavedAccountWithAnUnknownIceIsRefused() {
        val server = """{"kind":"%s","host":"h","port":1,"user":"u","password":"p"}"""
        val good = StoredSignIn.fromJson(saved.format(""","ice":"RelayOnly","ice_servers":[${server.format("TurnTls")}]""")).account
        assertEquals(listOf(IceServer(IceServer.Kind.TurnTls, "h", 1, "u", "p")), good.iceServers)
        for (odd in listOf(""","ice":"Always"""", ""","ice":null""", ""","ice":"On","ice_servers":[${server.format("TurnQuic")}]""")) {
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
