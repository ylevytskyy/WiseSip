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
        #expect(try account("anything").transport == .udp)
        #expect(accountPayload(try account(caFile: "/ca.pem"))["caFile"] as? String == "/ca.pem")
    }

    /// A TURN server over TLS needs it, whatever SIP goes over.
    @Test(arguments: ["udp", "tcp", "tls"]) func theCAFileIsKeptOverEveryTransport(_ transport: String) throws {
        let made = try account(transport, caFile: "/ca.pem")
        #expect(made.caFile == "/ca.pem")
        #expect(accountPayload(made)["caFile"] as? String == "/ca.pem")
    }

    @Test(arguments: [true, false]) func whetherItFollowsNetworkChangesGoesBothWays(_ follows: Bool) throws {
        let made = try accountOf(
            user: "u", password: "pw", domain: "d", port: 5070, transport: "udp", outboundProxy: nil, caFile: nil,
            followsNetworkChanges: follows)
        #expect(made.followsNetworkChanges == follows)
        #expect(accountPayload(made)["followsNetworkChanges"] as? Bool == follows)
        #expect(try !account().followsNetworkChanges)
    }

    // MARK: ICE

    private let servers: [(kind: String, server: Phone.ICEServer)] = [
        ("stun", .init(.stun, host: "stun.example.org")),
        ("turnUdp", .init(.turnUDP, host: "192.0.2.7", port: 3479, user: "anna", password: "turn-secret")),
        ("turnTcp", .init(.turnTCP, host: "2001:db8::7", port: 1, user: "boris", password: "другий")),
        ("turnTls", .init(.turnTLS, host: "turn.example.org", port: 65535, user: "clara", password: "third")),
    ]

    @Test func iceAndItsServersGoBothWays() throws {
        let settings: [(String, Phone.ICE)] = [("off", .off), ("on", .on), ("relayOnly", .relayOnly)]
        #expect(settings.map(\.1) == Phone.ICE.allCases && servers.map(\.server.kind) == Phone.ICEServer.Kind.allCases)
        for (name, ice) in settings {
            var made: [Phone.ICEServer] = []
            for (kind, s) in servers { made.append(try iceServerOf(kind: kind, host: s.host, port: Int(s.port), user: s.user, password: s.password)) }
            let account = try accountOf(
                user: "u", password: "pw", domain: "d", port: 5070, transport: "udp", outboundProxy: nil, caFile: nil, ice: name, iceServers: made)
            #expect(account.ice == ice)
            #expect(account.iceServers == servers.map(\.server))
            let listed = accountPayload(account)
            #expect(listed["ice"] as? String == name)
            let list = try #require(listed["iceServers"] as? [[String: Any]])
            #expect(list.map { $0["kind"] as? String } == servers.map(\.kind))
            #expect(list.map { $0["host"] as? String } == servers.map(\.server.host))
            #expect(list.map { $0["port"] as? Int } == [0, 3479, 1, 65535])
            #expect(list.map { $0["user"] as? String } == ["", "anna", "boris", "clara"])
            #expect(list.map { $0["password"] as? String } == ["", "turn-secret", "другий", "third"])
        }
    }

    @Test func anAccountThatNamesNoICEIsOffWithoutServers() throws {
        let account = try account()
        #expect(account.ice == .off && account.iceServers.isEmpty)
    }

    /// Read as "off", a phone that must show no address of its own would show them all.
    @Test func anUnknownICESettingIsRefusedAndNeverOff() {
        for ice in ["", "On", "relay-only", "relayonly", "all"] {
            #expect(throws: PhoneError.invalidArgument, "\(ice)") {
                try accountOf(
                    user: "u", password: "pw", domain: "d", port: 5070, transport: "udp", outboundProxy: nil, caFile: nil, ice: ice)
            }
        }
    }

    @Test func aServerOfAnUnknownKindOrPortIsRefused() {
        for (kind, port) in [("", 0), ("turn", 0), ("turnUDP", 0), ("stuns", 0), ("stun", -1), ("turnTls", 65536)] {
            #expect(throws: PhoneError.invalidArgument, "\(kind) \(port)") {
                try iceServerOf(kind: kind, host: "192.0.2.7", port: port, user: "u", password: "p")
            }
        }
    }
}
