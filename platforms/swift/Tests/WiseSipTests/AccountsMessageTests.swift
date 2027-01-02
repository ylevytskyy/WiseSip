import Foundation
import Testing

@testable import WiseSip

private let server = TestServer.current
private let serverNote: Comment = "run through scripts/with-testproxy.sh to set WISESIP_TEST_SERVER"

/// Two users for a live test. The test proxy takes any name and suites run in parallel, so each test names its own; the PBX
/// has only its two accounts.
private func liveUsers(_ server: TestServer, tag: String) -> (TestServer.User, TestServer.User) {
    guard server.kind == "testproxy" else { return (server.a, server.b) }
    return (
        TestServer.User(name: "acm\(tag)a", password: server.a.password),
        TestServer.User(name: "acm\(tag)b", password: server.b.password)
    )
}

private func liveAccount(_ user: TestServer.User, _ server: TestServer) -> Phone.Account {
    Phone.Account(user: user.name, password: user.password, domain: server.host, port: server.port)
}

private func freshKey() -> Data { Data((0..<32).map { _ in UInt8.random(in: 0...255) }) }

/// What the app's `save` closure was given, in order.
private final class Saved: @unchecked Sendable {
    private let lock = NSLock()
    private var blobs: [Data] = []
    var count: Int { lock.withLock { blobs.count } }
    var last: Data? { lock.withLock { blobs.last } }
    func endToEnd(key: Data = freshKey(), state: Data? = nil) -> EndToEnd {
        EndToEnd(key: key, state: state) { [self] blob in lock.withLock { blobs.append(blob) } }
    }
}

/// Every event of an `Accounts`, in order, read until its stream ends.
@MainActor private final class EventLog {
    private(set) var events: [Accounts.Event] = []
    private var task: Task<Void, Never>?

    init(_ accounts: Accounts) {
        let stream = accounts.events
        task = Task { [weak self] in
            for await event in stream { self?.events.append(event) }
        }
    }

    deinit { task?.cancel() }

    /// The message events of the account `user`, in the order they came.
    func messages(of user: String) -> [MessageEvent] {
        events.compactMap { event in
            guard event.account.user == user, case .message(let message) = event.kind else { return nil }
            return message
        }
    }

    func received(by user: String) -> [IncomingMessage] {
        messages(of: user).compactMap { if case .received(let message) = $0 { message } else { nil } }
    }

    func delivered(to user: String) -> [MessageID] {
        messages(of: user).compactMap { if case .delivered(let id) = $0 { id } else { nil } }
    }
}

/// Waits (up to `seconds`, polling) until `condition` holds; returns whether it did.
@MainActor @discardableResult
private func settle(seconds: Double = 30, _ condition: @MainActor () -> Bool) async -> Bool {
    let end = Date().addingTimeInterval(seconds)
    while Date() < end {
        if condition() { return true }
        try? await Task.sleep(for: .milliseconds(5))
    }
    return condition()
}

/// `task`'s value, or `CancellationError` when it has not finished in `seconds`: a send whose outcome never comes fails the
/// test instead of hanging it.
private func bounded<T: Sendable>(_ task: Task<T, any Error>, seconds: Double = 30) async throws -> T {
    let watchdog = Task {
        try? await Task.sleep(for: .seconds(seconds))
        task.cancel()
    }
    defer { watchdog.cancel() }
    return try await task.value
}

@MainActor private func registered(_ phones: Phone...) -> Bool {
    phones.allSatisfy { if case .registered = $0.registration { true } else { false } }
}

/// What the unit tests (no server) record of how `Accounts.add` made a core.
private final class MadeWith: @unchecked Sendable {
    private let lock = NSLock()
    private var types: [String]?
    private var e2e: EndToEnd?
    func note(_ messageTypes: [String], _ endToEnd: EndToEnd?) {
        lock.withLock {
            types = messageTypes
            e2e = endToEnd
        }
    }
    var messageTypes: [String]? { lock.withLock { types } }
    var endToEnd: EndToEnd? { lock.withLock { e2e } }
}

/// Two accounts on fake cores: 1111 is a plain phone, 1112 has an `EndToEnd` (whose saves `saved` records).
@MainActor private struct Rig {
    let accounts: Accounts
    let coreA = FakeCore(phoneKey: 201)
    let coreB = FakeCore(phoneKey: 202)
    let a = Phone.Account(user: "1111", password: "x", domain: "pbx.test")
    let b = Phone.Account(user: "1112", password: "x", domain: "pbx.test")
    let saved = Saved()
    let made = MadeWith()

    init() throws {
        let cores = ["1111": coreA, "1112": coreB]
        let made = made
        accounts = Accounts(bridge: FakeBridge(), media: .custom, makeCoreFor: { account, types, endToEnd throws(PhoneError) in
            guard let core = cores[account.user] else { throw .invalidArgument }
            made.note(types, endToEnd)
            return core
        })
        try accounts.add(a)
        try accounts.add(b, endToEnd: saved.endToEnd())
    }
}

@MainActor @Suite(.serialized, .timeLimit(.minutes(3))) struct AccountsMessageTests {
    // MARK: Acceptance 1 — on the test proxy

    @Test(.enabled(if: server != nil, serverNote))
    func aTextBetweenTwoAccountsIsTaggedWithItsAccountAndKeepsEachPhonesOrder() async throws {
        let server = try #require(server)
        let (userA, userB) = liveUsers(server, tag: "tag")
        let accounts = try Accounts(media: .custom)
        let a = liveAccount(userA, server), b = liveAccount(userB, server)
        let phoneA = try accounts.add(a, endToEnd: Saved().endToEnd())
        let phoneB = try accounts.add(b, endToEnd: Saved().endToEnd())
        let log = EventLog(accounts)
        #expect(await settle { registered(phoneA, phoneB) }, "the accounts did not register")

        let texts = ["Привіт 👋", "second", "third"]
        var receipts: [MessageReceipt] = []
        for text in texts {
            receipts.append(try await bounded(Task { try await accounts.sendMessage(from: a, to: userB.name, text: text) }))
        }
        #expect(receipts.allSatisfy { (200..<300).contains($0.status) })
        await settle { log.received(by: userB.name).count == 3 && log.delivered(to: userA.name).count == 3 }

        // 1202's side got the texts, encrypted, in the order they were sent; 1201's got their ids back in the same order.
        #expect(log.received(by: userB.name).map(\.text) == texts)
        #expect(log.received(by: userB.name).allSatisfy { $0.isEncrypted })
        // The ids as a set: two deliveries over UDP may be reordered on the way; the texts above keep their order.
        #expect(log.delivered(to: userA.name).count == 3)
        #expect(Set(log.delivered(to: userA.name)) == Set(receipts.map(\.id)))
        // Nothing is tagged with the other account.
        #expect(log.received(by: userA.name).isEmpty)
        #expect(log.delivered(to: userB.name).isEmpty)
        await accounts.stop()
    }

    // MARK: The debt item "Nil save with an E2E key"

    @Test(.enabled(if: server != nil, serverNote))
    func aStateChangeOfAnAccountsPhoneReachesTheAppsSaveClosure() async throws {
        let server = try #require(server)
        let (userA, userB) = liveUsers(server, tag: "sav")
        let accounts = try Accounts(media: .custom)
        let a = liveAccount(userA, server), b = liveAccount(userB, server)
        let savedA = Saved(), savedB = Saved()
        let phoneA = try accounts.add(a, endToEnd: savedA.endToEnd())
        let phoneB = try accounts.add(b, endToEnd: savedB.endToEnd())
        let log = EventLog(accounts)
        #expect(await settle { registered(phoneA, phoneB) }, "the accounts did not register")

        _ = try await bounded(Task { try await accounts.sendMessage(from: a, to: userB.name, text: "keep this state") })
        // The Core waits for `save` before the send goes out, so the sender has saved when its receipt is back.
        #expect(savedA.count > 0 && !(savedA.last?.isEmpty ?? true), "the sender's state was not saved")
        await settle { log.received(by: userB.name).count == 1 }
        #expect(savedB.count > 0 && !(savedB.last?.isEmpty ?? true), "the receiver's state was not saved")
        await accounts.stop()
    }

    // MARK: Acceptance 3 — during a call

    @Test(.enabled(if: server != nil, serverNote))
    func aTextDuringAnActiveCallLeavesTheCallAlone() async throws {
        let server = try #require(server)
        let (userA, userB) = liveUsers(server, tag: "cal")
        let accounts = try Accounts(media: .custom)
        let a = liveAccount(userA, server), b = liveAccount(userB, server)
        let phoneA = try accounts.add(a, endToEnd: Saved().endToEnd())
        let phoneB = try accounts.add(b, endToEnd: Saved().endToEnd())
        let log = EventLog(accounts)
        #expect(await settle { registered(phoneA, phoneB) }, "the accounts did not register")

        let call = try accounts.startCall(from: a, to: userB.name, video: false)
        #expect(await settle { phoneB.incomingCall != nil }, "no call rang")
        let far = try #require(phoneB.incomingCall)
        try far.answer(video: false)
        // Each call takes the sound when it becomes active, and the other is held a moment later: wait for that, too.
        #expect(
            await settle { call.state == .active && far.state == .active && Set([call.mode, far.mode]) == [.private, .held] },
            "the calls did not settle")
        let (stateA, modeA, stateB, modeB) = (call.state, call.mode, far.state, far.mode)
        // The log reads `events` on a task of its own, so it may lag behind what the calls show: take the snapshot of the
        // events only when the newest mode event of each call is the mode the call has.
        func newestMode(of target: Call) -> Accounts.Mode? {
            log.events.reversed().lazy.compactMap { event -> Accounts.Mode? in
                if case .mode(let changed, let mode) = event.kind, changed === target { return mode }
                return nil
            }.first
        }
        #expect(await settle { newestMode(of: call) == modeA && newestMode(of: far) == modeB }, "the log did not catch up")
        let before = log.events.count

        // An encrypted text one way and a plain message the other, while the call is up.
        let encrypted = try await bounded(Task { try await accounts.sendMessage(from: a, to: userB.name, text: "during the call") })
        let plain = try await bounded(
            Task {
                try await accounts.sendMessage(
                    from: b, to: userA.name, contentType: "text/plain; charset=UTF-8", body: Data("plain, too".utf8))
            })
        #expect((200..<300).contains(encrypted.status) && (200..<300).contains(plain.status))
        await settle { !log.received(by: userB.name).isEmpty && !log.received(by: userA.name).isEmpty }
        #expect(log.received(by: userB.name).first?.text == "during the call")
        #expect(log.received(by: userA.name).first?.text == "plain, too")
        #expect(log.received(by: userA.name).first?.isEncrypted == false)

        #expect(call.state == stateA && call.mode == modeA && far.state == stateB && far.mode == modeB)
        // A late event of the call's own set-up may still arrive after the snapshot; what must not come is a mode change or a
        // call whose state differs from the snapshot (the end-of-test checks above name the state itself).
        let changes = log.events[before...].filter {
            switch $0.kind {
            case .mode: true
            case .call(let changed), .incoming(let changed):
                changed === call ? changed.state != stateA : changed === far ? changed.state != stateB : true
            default: false
            }
        }
        #expect(changes.isEmpty, "the texts changed the call: \(changes.count) changing events")
        await accounts.stop()
    }

    // MARK: Message types reach the real Core

    @Test(.enabled(if: server != nil, serverNote))
    func theMessageTypesGivenToAddReachTheRealCore() async throws {
        let server = try #require(server)
        let (userA, userB) = liveUsers(server, tag: "typ")
        let accounts = try Accounts(media: .custom)
        let a = liveAccount(userA, server), b = liveAccount(userB, server)
        let phoneA = try accounts.add(a)
        let phoneB = try accounts.add(b, messageTypes: ["text/plain", "application/json"])
        let log = EventLog(accounts)
        #expect(await settle { registered(phoneA, phoneB) }, "the accounts did not register")

        let json = Data(#"{"k":[1,2,"é"]}"#.utf8)
        let receipt = try await bounded(
            Task { try await accounts.sendMessage(from: a, to: userB.name, contentType: "application/json", body: json) })
        #expect((200..<300).contains(receipt.status))
        await settle { !log.received(by: userB.name).isEmpty }
        let got = try #require(log.received(by: userB.name).first, "the type was not accepted")
        #expect(got.body == json && got.contentType == "application/json" && !got.isEncrypted)
        await accounts.stop()
    }

    // MARK: Acceptance 2 — refusals

    @Test func anAccountThatIsNotInTheAccountsIsInvalidArgumentForBothOverloads() async throws {
        let rig = try Rig()
        let stranger = Phone.Account(user: "9999", password: "x", domain: "pbx.test")
        await #expect(throws: PhoneError.invalidArgument) {
            try await rig.accounts.sendMessage(from: stranger, to: "1111", text: "hello")
        }
        await #expect(throws: PhoneError.invalidArgument) {
            try await rig.accounts.sendMessage(from: stranger, to: "1111", contentType: "text/plain", body: Data("x".utf8))
        }
        // Same user on another domain is another account.
        let otherDomain = Phone.Account(user: "1111", password: "x", domain: "elsewhere.test")
        await #expect(throws: PhoneError.invalidArgument) {
            try await rig.accounts.sendMessage(from: otherDomain, to: "1112", contentType: "text/plain", body: Data("x".utf8))
        }
        #expect(rig.coreA.commands.isEmpty && rig.coreB.commands.isEmpty, "nothing may reach a core")
    }

    @Test func afterStopBothOverloadsThrowStopped() async throws {
        let rig = try Rig()
        await rig.accounts.stop()
        await #expect(throws: PhoneError.stopped) {
            try await rig.accounts.sendMessage(from: rig.b, to: "1111", text: "hello")
        }
        await #expect(throws: PhoneError.stopped) {
            try await rig.accounts.sendMessage(from: rig.a, to: "1112", contentType: "text/plain", body: Data("x".utf8))
        }
        #expect(rig.coreA.commands == [.stop] && rig.coreB.commands == [.stop], "a send reached a stopped core")
    }

    // MARK: Routing, on fake cores

    @Test func aMessageOfAnAccountsPhoneIsAnEventTaggedWithItsAccount() async throws {
        let rig = try Rig()
        let log = EventLog(rig.accounts)
        rig.coreA.send(.messageReceived(from: "sip:1112@pbx.test", body: Data("plain".utf8)))
        rig.coreB.send(.e2eText(from: "1111@pbx.test", senderID: 7, text: "secret"))
        rig.coreB.send(.e2eDelivered(id: 3))
        #expect(await settle { log.messages(of: "1111").count == 1 && log.messages(of: "1112").count == 2 })

        let plain = try #require(log.received(by: "1111").first)
        #expect(plain.text == "plain" && !plain.isEncrypted)
        let secret = try #require(log.received(by: "1112").first)
        #expect(secret.text == "secret" && secret.isEncrypted && secret.senderMessageID == MessageID(rawValue: 7))
        #expect(log.delivered(to: "1112") == [MessageID(rawValue: 3)])
        #expect(log.delivered(to: "1111").isEmpty)
    }

    @Test func anAccountsPhoneKeepsNoMessagesWhileItsEventsCarryThem() async throws {
        let core = FakeCore(phoneKey: 204)
        let accounts = Accounts(bridge: FakeBridge(), media: .custom, makeCoreFor: { _, _, _ throws(PhoneError) in core })
        let account = Phone.Account(user: "1113", password: "x", domain: "pbx.test")
        let phone = try accounts.add(account)
        let log = EventLog(accounts)
        core.send(.messageReceived(from: "sip:1112@pbx.test", body: Data("plain".utf8)))
        core.send(.e2eDelivered(id: 3))
        #expect(await settle { log.messages(of: "1113").count == 2 })

        // Its `messages` buffers nothing: once the phone stops, the stream ends without an element.
        _ = await accounts.stop()
        let kept = Task { @MainActor in
            var count = 0
            for await _ in phone.messages { count += 1 }
            return count
        }
        #expect(try await bounded(Task { await kept.value }, seconds: 5) == 0)
    }

    @Test func bothOverloadsGoToTheCoreOfTheNamedAccountAndGetTheirOwnOutcome() async throws {
        let rig = try Rig()
        let body = Data("a body".utf8)
        let plain = Task { try await rig.accounts.sendMessage(from: rig.a, to: "1112", contentType: "text/plain", body: body) }
        #expect(await settle { rig.coreA.sentMessageID(body: body) != nil })
        let plainID = try #require(rig.coreA.sentMessageID(body: body))
        rig.coreA.send(.messageSent(id: plainID, status: 202))
        let receipt = try await bounded(plain)
        #expect(receipt == MessageReceipt(id: MessageID(rawValue: plainID), status: 202))

        let secret = Task { try await rig.accounts.sendMessage(from: rig.b, to: "1111", text: "a text") }
        #expect(await settle { rig.coreB.e2eID(text: "a text") != nil })
        let secretID = try #require(rig.coreB.e2eID(text: "a text"))
        rig.coreB.send(.e2eFailed(id: secretID, status: 404, reason: "no such user"))
        await #expect(throws: MessageFailure(id: MessageID(rawValue: secretID), status: 404, reason: "no such user")) {
            try await bounded(secret)
        }
        #expect(rig.coreA.commands.contains(.sendMessage("1112", contentType: "text/plain", body: body)))
        #expect(rig.coreB.commands.contains(.e2eSendText("1111", text: "a text")))
        #expect(!rig.coreA.commands.contains { if case .e2eSendText = $0 { true } else { false } })
    }

    @Test func aTextFromAnAccountWithoutEndToEndIsWrongStateAndSendsNothing() async throws {
        let rig = try Rig()
        await #expect(throws: PhoneError.wrongState) {
            try await rig.accounts.sendMessage(from: rig.a, to: "1112", text: "no key here")
        }
        #expect(rig.coreA.commands.isEmpty)
    }

    // MARK: What add gives the core

    @Test func addGivesItsMessageTypesAndEndToEndToTheCoreAndKeepsItsDefaults() async throws {
        let rig = try Rig()
        // 1112 was added with an EndToEnd and the default types.
        #expect(rig.made.messageTypes == ["text/plain"])
        let given = try #require(rig.made.endToEnd)
        given.save(Data([1, 2, 3]))
        #expect(rig.saved.last == Data([1, 2, 3]), "the core was not given the app's own save closure")

        let accounts = Accounts(bridge: FakeBridge(), media: .custom, makeCoreFor: { _, types, endToEnd throws(PhoneError) in
            rig.made.note(types, endToEnd)
            return FakeCore(phoneKey: 203)
        })
        try accounts.add(rig.a, messageTypes: ["text/plain", "application/json"])
        #expect(rig.made.messageTypes == ["text/plain", "application/json"])
        #expect(rig.made.endToEnd == nil)
    }
}
