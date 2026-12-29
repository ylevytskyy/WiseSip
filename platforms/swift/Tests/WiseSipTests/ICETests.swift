import CWiseSip
import Foundation
import Testing

@testable import WiseSip

/// The ICE setting of an account and its servers, down to what a phone sends for them.
@Suite struct ICETests {
    private typealias Server = Phone.ICEServer

    private func account(_ ice: Phone.ICE, _ servers: [Phone.ICEServer] = [], port: UInt16 = 5060) -> Phone.Account {
        Phone.Account(user: "7", password: "pw", domain: "127.0.0.1", port: port, ice: ice, iceServers: servers)
    }

    /// One of each kind, each field with a value of its own.
    private let everyKind: [Phone.ICEServer] = [
        Phone.ICEServer(.stun, host: "stun.test"),
        Phone.ICEServer(.turnUDP, host: "192.0.2.1", port: 3479, user: "anna", password: "word-a"),
        Phone.ICEServer(.turnTCP, host: "2001:db8::1", port: 443, user: "ben", password: "word-b"),
        Phone.ICEServer(.turnTLS, host: "turn.test", user: "cleo", password: "word-c"),
    ]

    // MARK: To the Core

    private struct Raw: Equatable {
        var size: Int, kind: Int, host: String, port: Int, user: String, password: String
    }

    @Test func anAccountWithServersMapsToTheConfigOfTheCore() {
        let config = CoreConfig(account: account(.on, everyKind))
        #expect(config.iceValue == Int32(WS_ICE_ON))
        let raw = CoreConfig.withICEServers(config.iceServers) { pointers, count in
            (0..<count).compactMap { index -> Raw? in
                guard let server = pointers?[index]?.pointee else { return nil }
                return Raw(
                    size: Int(server.struct_size), kind: Int(server.kind), host: String(cString: server.host),
                    port: Int(server.port), user: String(cString: server.username), password: String(cString: server.password))
            }
        }
        let size = MemoryLayout<WsIceServer>.size
        #expect(
            raw == [
                Raw(size: size, kind: WS_ICE_SERVER_STUN, host: "stun.test", port: 0, user: "", password: ""),
                Raw(size: size, kind: WS_ICE_SERVER_TURN_UDP, host: "192.0.2.1", port: 3479, user: "anna", password: "word-a"),
                Raw(size: size, kind: WS_ICE_SERVER_TURN_TCP, host: "2001:db8::1", port: 443, user: "ben", password: "word-b"),
                Raw(size: size, kind: WS_ICE_SERVER_TURN_TLS, host: "turn.test", port: 0, user: "cleo", password: "word-c"),
            ])
    }

    @Test func eachICESettingBecomesItsValueOfTheCore() {
        let values = Phone.ICE.allCases.map { Int(CoreConfig(account: account($0)).iceValue) }
        #expect(Phone.ICE.allCases == [.off, .on, .relayOnly])
        #expect(values == [WS_ICE_OFF, WS_ICE_ON, WS_ICE_RELAY_ONLY])
    }

    @Test func anAccountThatNamesNoICEIsOffWithoutServers() {
        let account = Phone.Account(user: "7", password: "pw", domain: "d")
        #expect(account.ice == .off)
        #expect(account.iceServers.isEmpty)
        #expect(Int(CoreConfig(account: account).iceValue) == WS_ICE_OFF)
    }

    // MARK: Saved accounts

    @Test func aSavedAccountKeepsICEAndEveryServer() throws {
        for ice in Phone.ICE.allCases {
            let account = account(ice, everyKind)
            #expect(try JSONDecoder().decode(Phone.Account.self, from: JSONEncoder().encode(account)) == account)
        }
    }

    @Test func anAccountSavedBeforeICEIsOff() throws {
        let old =
            #"{"user":"1201","password":"pw","domain":"pbx.example","port":5071,"transport":{"tls":{}},"mediaEncryption":"required","keyExchange":"dtls"}"#
        let account = try JSONDecoder().decode(Phone.Account.self, from: Data(old.utf8))
        #expect(
            account
                == Phone.Account(
                    user: "1201", password: "pw", domain: "pbx.example", port: 5071, transport: .tls,
                    mediaEncryption: .required, keyExchange: .dtls))
        #expect(account.ice == .off)
    }

    /// A setting or a kind this SDK does not know must not become Off, or be left out.
    @Test func aSavedAccountWithAnUnknownICEIsRefused() {
        let start = #"{"user":"7","password":"pw","domain":"d","port":5060,"transport":{"udp":{}},"#
        let good = start + #""ice":"relayOnly","iceServers":[{"kind":"turnUDP","host":"h","port":1,"user":"u","password":"p"}]}"#
        #expect(throws: Never.self) { try JSONDecoder().decode(Phone.Account.self, from: Data(good.utf8)) }
        for odd in [
            start + #""ice":"always"}"#,
            start + #""ice":"on","iceServers":[{"kind":"turnQUIC","host":"h","port":1,"user":"u","password":"p"}]}"#,
        ] {
            #expect(throws: DecodingError.self) { try JSONDecoder().decode(Phone.Account.self, from: Data(odd.utf8)) }
        }
    }

    // MARK: Printing

    @Test func noPrintedTextHasThePasswordOfAServer() {
        let account = account(.relayOnly, [Server(.turnTLS, host: "turn.test", port: 443, user: "anna", password: "s3cret-word")])
        let server = account.iceServers[0]
        let event = Accounts.Event(account: account, kind: .registration(.registering))
        var texts = [
            String(describing: server), String(reflecting: server), "\(account.iceServers)",
            String(reflecting: account.iceServers), String(describing: account), String(reflecting: account),
            String(describing: event), String(reflecting: event),
        ]
        for value in [server, account.iceServers, account, event, CoreConfig(account: account)] as [Any] {
            var dumped = ""
            dump(value, to: &dumped)
            texts.append(dumped)
        }
        for text in texts {
            #expect(!text.contains("s3cret-word"), "the password is shown: \(text)")
            #expect(text.contains("turn.test") && text.contains("anna"), "the server is not named: \(text)")
        }
        #expect(String(describing: account).contains("relayOnly"))
    }

    // MARK: What a phone sends

    @MainActor private func call(_ phone: Phone) async throws {
        let call = try phone.startCall(to: "1003", video: false)
        _ = try await call.ended()
    }

    @Test @MainActor func aCallOffersWhatTheAccountSays() async throws {
        let turn = try ICETestServer(password: "word")
        let servers = [Server(.turnUDP, host: "127.0.0.1", port: turn.port, user: "anna", password: "word")]
        var offered: [Phone.ICE: [String]] = [:]
        for ice in Phone.ICE.allCases {
            let sip = try SIPTestServer()
            let phone = try await Phone.register(account(ice, servers, port: sip.port), media: .custom)
            try await call(phone)
            await phone.stop()
            let offer = try #require(sip.offers.all.first, "\(ice): no call")
            #expect(offer.contains("a=ice-ufrag:") == (ice != .off), "\(ice): \(offer)")
            offered[ice] = offer.components(separatedBy: "\r\n").filter { $0.hasPrefix("a=candidate:") }
        }
        #expect(offered[.off] == [])
        let on = try #require(offered[.on]), relayOnly = try #require(offered[.relayOnly])
        #expect(on.contains { $0.contains(" typ host") }, "\(on)")
        #expect(!relayOnly.isEmpty && relayOnly.allSatisfy { $0.contains(" \(ICETestServer.relayed) 50000 typ relay") }, "\(relayOnly)")
    }

    @Test @MainActor func everyServerIsAskedWithItsOwnUserAndPassword() async throws {
        let sip = try SIPTestServer()
        let stun = try ICETestServer(password: ""), a = try ICETestServer(password: "word-a")
        let b = try ICETestServer(password: "word-b")
        // The first is nobody's address, so whoever asks at the host of another asks nobody.
        let servers = [
            Server(.turnUDP, host: "192.0.2.1", user: "nobody", password: "word"),
            Server(.stun, host: "127.0.0.1", port: stun.port),
            Server(.turnUDP, host: "127.0.0.1", port: a.port, user: "anna", password: "word-a"),
            Server(.turnUDP, host: "127.0.0.1", port: b.port, user: "ben", password: "word-b"),
        ]
        let phone = try await Phone.register(account(.on, servers, port: sip.port), media: .custom)
        try await call(phone)
        await phone.stop()
        #expect(Set(stun.asked.all) == [.init(method: "binding", user: nil)])
        #expect(a.users == ["anna"])
        #expect(b.users == ["ben"])
    }

    // MARK: Another list

    @Test @MainActor func aNewListIsForTheCallsAfterIt() async throws {
        let sip = try SIPTestServer()
        let turn = try ICETestServer(password: "new")
        func servers(_ user: String, _ password: String) -> [Phone.ICEServer] {
            [Server(.turnUDP, host: "127.0.0.1", port: turn.port, user: user, password: password)]
        }
        let account = account(.relayOnly, servers("anna", "old"), port: sip.port)
        let phone = try await Phone.register(account, media: .custom)
        try await call(phone)
        #expect(turn.users == [nil])
        // Without a relay a phone that may use nothing else calls nobody.
        #expect(sip.offers.all.isEmpty)

        try phone.setICEServers(servers("ben", "new"))
        turn.asked.clear()
        try await call(phone)
        #expect(turn.users == ["ben"])
        #expect(sip.offers.all.count == 1)
        #expect(phone.account == account)

        try phone.setICEServers([])
        turn.asked.clear()
        try await call(phone)
        #expect(turn.asked.all.isEmpty)
        #expect(sip.offers.all.count == 1)
        await phone.stop()
        #expect(throws: PhoneError.stopped) { try phone.setICEServers([]) }
    }

    @Test @MainActor func aListThatCannotBeIsRefusedAndChangesNothing() async throws {
        let sip = try SIPTestServer()
        let turn = try ICETestServer(password: "word")
        let good = [Server(.turnUDP, host: "127.0.0.1", port: turn.port, user: "anna", password: "word")]
        let phone = try await Phone.register(account(.relayOnly, good, port: sip.port), media: .custom)
        let bad: [([Phone.ICEServer], PhoneError)] = [
            ([Server(.turnUDP, host: "turn:h", user: "u", password: "p")], .invalidArgument),
            ([Server(.turnUDP, host: "", user: "u", password: "p")], .invalidArgument),
            ([Server(.turnUDP, host: "h\0", user: "u", password: "p")], .invalidArgument),
            ([Server(.turnUDP, host: "h", user: "u\0", password: "p")], .invalidArgument),
            ([Server(.turnUDP, host: "h", user: "u", password: "p\0")], .invalidArgument),
            ([Server(.turnUDP, host: "h", password: "p")], .invalidArgument),
            ([Server(.turnUDP, host: "h", user: "u")], .invalidArgument),
            ([Server(.stun, host: "a"), Server(.stun, host: "b")], .unsupported),
        ]
        for (servers, error) in bad {
            #expect(throws: error, "\(servers)") { try phone.setICEServers(servers) }
            #expect(throws: error, "\(servers)") { try Phone(account: account(.on, servers, port: sip.port), media: .custom) }
        }
        try await call(phone)
        #expect(turn.users == ["anna"])
        await phone.stop()
    }

    // MARK: The way of the media

    @Test func theCoresWordOnAWayIsCopiedWithItsStream() {
        let changes: [(Int, CoreCallChange)] = [
            (WS_CHANGE_ICE_INTERRUPTED, .iceInterrupted), (WS_CHANGE_ICE_FAILED, .iceFailed), (WS_CHANGE_ICE_RESTORED, .iceRestored),
        ]
        let streams: [(Int, CoreStream?)] = [(0, nil), (WS_STREAM_AUDIO, .audio), (WS_STREAM_VIDEO, .video), (9, .unknown(9))]
        for (raw, change) in changes {
            for (number, stream) in streams {
                var event = WsEvent()
                event.kind = Int32(WS_EVENT_CALL)
                event.change = Int32(raw)
                event.ice_stream = Int32(number)
                #expect(CoreEvent(event).change == change)
                #expect(CoreEvent(event).stream == stream)
            }
        }
    }

    @Test @MainActor func aCallShowsTheWayOfEachStream() async throws {
        let core = FakeCore()
        let phone = Phone(core: core)
        let active = CoreCallInfo.fake(id: 1, direction: .incoming, state: .active, answered: true)
        core.send(.call(.created, .fake(id: 1, direction: .incoming, state: .incoming)))
        var calls = phone.incomingCalls.makeAsyncIterator()
        let call = try #require(await calls.next())
        #expect([call.audioPath, call.videoPath] == [.normal, .normal])

        func after(_ change: CoreCallChange, _ stream: CoreStream?) async -> [Call.MediaPath] {
            core.send(.call(change, active, stream: stream))
            // The next registration is stored after it.
            core.send(.registration(.registered, expires: 60 + Int.random(in: 1...1_000_000)))
            let before = phone.registration
            while phone.registration == before { await Task.yield() }
            return [call.audioPath, call.videoPath]
        }
        #expect(await after(.iceInterrupted, .audio) == [.interrupted, .normal])
        #expect(await after(.iceFailed, .video) == [.interrupted, .failed])
        #expect(await after(.answered, nil) == [.interrupted, .failed])
        #expect(await after(.iceInterrupted, .unknown(9)) == [.interrupted, .failed])
        #expect(await after(.iceRestored, .audio) == [.normal, .failed])
        #expect(await after(.iceInterrupted, .video) == [.normal, .interrupted])
        #expect(await after(.iceRestored, .video) == [.normal, .normal])
        #expect(call.state == .active)
    }

    /// It takes the 15 s that the Core gives a call to find its way.
    @Test @MainActor func aWayThatIsNotFoundIsShown() async throws {
        let silent = try UDPServer { _ in nil }
        let answer = [
            "v=0", "o=- 1 1 IN IP4 127.0.0.1", "s=-", "c=IN IP4 127.0.0.1", "t=0 0", "a=ice-ufrag:farr",
            "a=ice-pwd:farawayfarawayfaraway1234", "m=audio \(silent.port) RTP/AVP 0", "a=rtcp-mux", "a=sendrecv",
            "a=candidate:1 1 UDP 2130706431 127.0.0.1 \(silent.port) typ host",
        ].joined(separator: "\r\n") + "\r\n"
        let sip = try SIPTestServer(answer: answer)
        let phone = try await Phone.register(account(.on, port: sip.port), media: .custom)
        let call = try await phone.dial("1003", video: false)
        #expect(call.audioPath == .normal)
        let deadline = ContinuousClock.now + .seconds(30)
        while call.audioPath == .normal, ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(50)) }
        #expect([call.audioPath, call.videoPath] == [.failed, .normal])
        #expect(call.state == .active)
        await phone.stop()
    }
}
