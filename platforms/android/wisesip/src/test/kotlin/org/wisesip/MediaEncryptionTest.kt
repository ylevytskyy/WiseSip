package org.wisesip

import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Test
import org.wisesip.internal.EncryptionCodes
import org.wisesip.internal.encryptionCodes

/**
 * The encryption settings of an [Account], down to the Core. The test server speaks no TLS, so what arrives there shows in the
 * Core's refusal; the calls themselves are made by the SRTP stages of scripts/verify-sdks.sh.
 */
class MediaEncryptionTest {
    private fun account(encryption: MediaEncryption, keys: KeyExchange) = Account(
        TestServer.a.name, TestServer.a.password, TestServer.host, TestServer.port,
        mediaEncryption = encryption, keyExchange = keys,
    )

    private fun outcomeOf(account: Account): Registration = runBlocking {
        val phone = Phone(account, MediaOptions.Custom)
        try {
            withTimeout(15_000) { phone.registration.first { it !is Registration.Registering } }
        } finally {
            phone.stop()
        }
    }

    @Test
    fun eachSettingHasItsValueOfTheCore() {
        assertEquals(listOf(0, 1, 2), listOf(MediaEncryption.Off, MediaEncryption.Optional, MediaEncryption.Required).map { it.code })
        assertEquals(listOf(0, 1), listOf(KeyExchange.Sdes, KeyExchange.Dtls).map { it.code })
    }

    /** What `phoneStart` is given: the Core tells Optional from Required only in a call. */
    @Test
    fun eachAccountGivesTheCoreItsOwnTwoValues() {
        for ((encryption, code) in listOf(MediaEncryption.Off to 0, MediaEncryption.Optional to 1, MediaEncryption.Required to 2)) {
            for ((keys, keyCode) in listOf(KeyExchange.Sdes to 0, KeyExchange.Dtls to 1)) {
                assertEquals(EncryptionCodes(code, keyCode), account(encryption, keys).encryptionCodes)
            }
        }
    }

    @Test
    fun anAccountThatNamesNoEncryptionIsOffWithSdes() {
        val account = Account("7", "pw", "d", transport = Transport.Tls)

        assertEquals(MediaEncryption.Off, account.mediaEncryption)
        assertEquals(KeyExchange.Sdes, account.keyExchange)
    }

    @Test
    fun anEncryptedAccountWithoutTlsFailsItsRegistrationWithTheReason() {
        for (encryption in listOf(MediaEncryption.Optional, MediaEncryption.Required)) {
            for (keys in KeyExchange.entries) {
                assertEquals(
                    "$encryption $keys",
                    Registration.Failed(null, "media encryption needs SIP over TLS"),
                    outcomeOf(account(encryption, keys)),
                )
            }
        }
    }

    /** The two settings are not mixed up: the other way round this pair is Optional. */
    @Test
    fun anAccountWithEncryptionOffRegistersWhateverItsKeyExchangeIs() {
        val outcome = outcomeOf(account(MediaEncryption.Off, KeyExchange.Dtls))

        assert(outcome is Registration.Registered) { "$outcome" }
    }
}
