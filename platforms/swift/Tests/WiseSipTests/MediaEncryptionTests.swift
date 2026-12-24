import CWiseSip
import Foundation
import Testing

@testable import WiseSip

@Suite struct MediaEncryptionTests {
    private func account(
        _ encryption: Phone.MediaEncryption, _ keys: Phone.KeyExchange, transport: Phone.Transport = .tls
    ) -> Phone.Account {
        Phone.Account(
            user: "7", password: "pw", domain: "d", transport: transport, mediaEncryption: encryption, keyExchange: keys)
    }

    private func raw(_ account: Phone.Account) -> [Int] {
        let raw = CoreConfig(account: account).encryption
        return [Int(raw.media_encryption), Int(raw.key_exchange)]
    }

    @Test func eachSettingBecomesItsValueOfTheCore() {
        #expect(raw(account(.off, .sdes)) == [WS_MEDIA_ENCRYPTION_OFF, WS_KEY_EXCHANGE_SDES])
        #expect(raw(account(.optional, .sdes)) == [WS_MEDIA_ENCRYPTION_OPTIONAL, WS_KEY_EXCHANGE_SDES])
        #expect(raw(account(.required, .sdes)) == [WS_MEDIA_ENCRYPTION_REQUIRED, WS_KEY_EXCHANGE_SDES])
        #expect(raw(account(.off, .dtls)) == [WS_MEDIA_ENCRYPTION_OFF, WS_KEY_EXCHANGE_DTLS])
        #expect(raw(account(.optional, .dtls)) == [WS_MEDIA_ENCRYPTION_OPTIONAL, WS_KEY_EXCHANGE_DTLS])
        #expect(raw(account(.required, .dtls)) == [WS_MEDIA_ENCRYPTION_REQUIRED, WS_KEY_EXCHANGE_DTLS])
    }

    @Test func anAccountThatNamesNoEncryptionIsOffWithSDES() {
        let account = Phone.Account(user: "7", password: "pw", domain: "d", transport: .tls)
        #expect(account.mediaEncryption == .off)
        #expect(account.keyExchange == .sdes)
        #expect(raw(account) == [WS_MEDIA_ENCRYPTION_OFF, WS_KEY_EXCHANGE_SDES])
    }

    @Test func aSavedAccountKeepsItsEncryption() throws {
        for encryption in Phone.MediaEncryption.allCases {
            for keys in Phone.KeyExchange.allCases {
                let account = account(encryption, keys)
                #expect(try JSONDecoder().decode(Phone.Account.self, from: JSONEncoder().encode(account)) == account)
            }
        }
    }

    @Test func anAccountSavedBeforeEncryptionIsOffWithSDES() throws {
        let old =
            #"{"user":"1201","password":"pw","domain":"pbx.example","port":5071,"transport":{"tls":{}},"outboundProxy":"p:5071","caFile":"/ca.pem"}"#
        let account = try JSONDecoder().decode(Phone.Account.self, from: Data(old.utf8))
        #expect(
            account
                == Phone.Account(
                    user: "1201", password: "pw", domain: "pbx.example", port: 5071, transport: .tls,
                    outboundProxy: "p:5071", caFile: "/ca.pem"))
    }

    /// A setting this SDK does not know must not become Off.
    @Test func aSavedAccountWithAnUnknownEncryptionIsRefused() {
        let odd =
            #"{"user":"7","password":"pw","domain":"d","port":5061,"transport":{"tls":{}},"mediaEncryption":"always","keyExchange":"sdes"}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(Phone.Account.self, from: Data(odd.utf8)) }
    }

    /// The Core refuses before it connects, so nothing needs to listen there. Off with DTLS says nothing of the kind: the
    /// two settings are not mixed up.
    @Test @MainActor func encryptionWithoutTLSFailsTheRegistrationWithTheReason() async throws {
        for (encryption, keys) in [(Phone.MediaEncryption.optional, Phone.KeyExchange.sdes), (.required, .sdes), (.required, .dtls)] {
            await #expect(throws: RegistrationFailure(status: nil, reason: "media encryption needs SIP over TLS")) {
                try await register(encryption, keys)
            }
        }
        do {
            try await register(.off, .dtls)
        } catch let failure as RegistrationFailure {
            #expect(!failure.reason.contains("encryption"))
        }
    }

    @MainActor private func register(_ encryption: Phone.MediaEncryption, _ keys: Phone.KeyExchange) async throws {
        var account = account(encryption, keys, transport: .tcp)
        account.domain = "127.0.0.1"
        account.port = 1
        await (try await Phone.register(account, media: .custom)).stop()
    }
}
