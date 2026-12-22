import Testing
import WiseSip

@testable import AccountMapping

/// The twin of `MappingTest.kt` for the account (scripts/test-expo-account-mapping.sh).
@Suite struct AccountMappingTests {
    private func account(
        _ transport: String = "tls", _ encryption: String = "off", _ keys: String = "sdes", caFile: String? = nil
    ) throws(PhoneError) -> Phone.Account {
        try accountOf(
            user: "u", password: "pw", domain: "d", port: 5071, transport: transport, outboundProxy: "p:1", caFile: caFile,
            mediaEncryption: encryption, keyExchange: keys)
    }

    @Test func theEncryptionSettingsGoBothWays() throws {
        let encryptions: [(String, Phone.MediaEncryption)] = [("off", .off), ("optional", .optional), ("required", .required)]
        let exchanges: [(String, Phone.KeyExchange)] = [("sdes", .sdes), ("dtls", .dtls)]
        for (name, encryption) in encryptions {
            for (keys, exchange) in exchanges {
                let account = try account("tls", name, keys)
                #expect(account.mediaEncryption == encryption)
                #expect(account.keyExchange == exchange)
                let listed = accountPayload(account)
                #expect(listed["mediaEncryption"] as? String == name)
                #expect(listed["keyExchange"] as? String == keys)
            }
        }
    }

    @Test func anAccountThatNamesNoEncryptionIsOffWithSDES() throws {
        let account = try accountOf(
            user: "u", password: "pw", domain: "d", port: 5071, transport: "tls", outboundProxy: nil, caFile: nil)
        #expect(account == Phone.Account(user: "u", password: "pw", domain: "d", port: 5071, transport: .tls))
    }

    /// The Core then fails the registration with the reason; dropped here, the calls would be plain in silence.
    @Test func encryptionStaysOnAnAccountThatIsNotTLS() throws {
        for transport in ["udp", "tcp"] {
            #expect(try account(transport, "required", "dtls").mediaEncryption == .required)
        }
    }

    @Test func anUnknownEncryptionSettingIsRefusedAndNeverOff() {
        for (encryption, keys) in [("Required", "sdes"), ("", "sdes"), ("required", "zrtp"), ("off", "")] {
            #expect(throws: PhoneError.invalidArgument) { try account("tls", encryption, keys) }
        }
    }

    @Test func theOtherFieldsAreAsBefore() throws {
        #expect(
            try account(caFile: "/ca.pem")
                == Phone.Account(
                    user: "u", password: "pw", domain: "d", port: 5071, transport: .tls, outboundProxy: "p:1", caFile: "/ca.pem"))
        #expect(try account("tcp", caFile: "/ca.pem").caFile == nil)
        #expect(try account("anything").transport == .udp)
        #expect(accountPayload(try account(caFile: "/ca.pem"))["caFile"] as? String == "/ca.pem")
    }
}
