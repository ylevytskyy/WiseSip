import Foundation
import Testing

@testable import WiseSip

private let server = TestServer.current
private let serverNote: Comment = "run through scripts/with-testproxy.sh to set WISESIP_TEST_SERVER"

/// Two users for the live tests. The testproxy takes any name, and suites run in parallel, so each test names its own;
/// the PBX has only its two accounts.
private func liveUsers(_ server: TestServer, tag: String) -> (TestServer.User, TestServer.User) {
    guard server.kind == "testproxy" else { return (server.a, server.b) }
    return (
        TestServer.User(name: "msg\(tag)a", password: server.a.password),
        TestServer.User(name: "msg\(tag)b", password: server.b.password)
    )
}

private func account(_ user: TestServer.User, _ server: TestServer) -> Phone.Account {
    Phone.Account(user: user.name, password: user.password, domain: server.host, port: server.port)
}

private enum Next: Equatable {
    case event(MessageEvent)
    /// The stream finished.
    case ended
    /// Nothing came, and the stream did not finish, within the time.
    case timedOut
}

private final class Flag: @unchecked Sendable {
    private let lock = NSLock()
    private var raised = false
    func raise() { lock.withLock { raised = true } }
    var isRaised: Bool { lock.withLock { raised } }
}

/// What `stream` does next: an event, its end, or nothing within `seconds`.
private func read(_ stream: AsyncStream<MessageEvent>, seconds: Double = 5) async -> Next {
    let timedOut = Flag()
    let reader = Task { () -> Next in
        for await event in stream { return .event(event) }
        return .ended
    }
    let timer = Task {
        try? await Task.sleep(for: .seconds(seconds))
        timedOut.raise()
        reader.cancel()
    }
    defer { timer.cancel() }
    let result = await reader.value
    return result == .ended && timedOut.isRaised ? .timedOut : result
}

/// The next event of `stream`, or nil when none comes within `seconds` (or the stream has ended).
private func next(_ stream: AsyncStream<MessageEvent>, seconds: Double = 5) async -> MessageEvent? {
    if case .event(let event) = await read(stream, seconds: seconds) { return event }
    return nil
}

@MainActor private func settle(attempts: Int = 6000, _ until: @MainActor () -> Bool) async {
    for _ in 0..<attempts {
        if until() { return }
        try? await Task.sleep(for: .milliseconds(5))
    }
}

private func sendMessageCommands(_ core: FakeCore) -> [FakeCore.Command] {
    core.commands.filter { if case .sendMessage = $0 { true } else { false } }
}

/// The value of a task the test made, cancelled with the test (a time limit): awaiting `value` alone ignores the test's
/// cancellation, so a send whose answer never comes would hang the whole run instead of failing it.
private func valueOf<T: Sendable>(_ task: Task<T, any Error>) async throws -> T {
    try await withTaskCancellationHandler { try await task.value } onCancel: { task.cancel() }
}

@MainActor @Suite(.timeLimit(.minutes(1))) struct MessageTests {
    // MARK: On the test proxy

    @Test(.enabled(if: server != nil, serverNote))
    func aPlainTextArrivesExactAndUnencrypted() async throws {
        let server = try #require(server)
        let (userA, userB) = liveUsers(server, tag: "plain")
        let a = try await Phone.register(account(userA, server), media: .custom)
        let b = try await Phone.register(account(userB, server), media: .custom)
        let text = "Привіт 👋"

        let receipt = try await a.sendMessage(
            to: userB.name, contentType: "text/plain; charset=UTF-8", body: Data(text.utf8))
        #expect((200..<300).contains(receipt.status))

        guard case .received(let message) = await next(b.messages) else {
            Issue.record("B raised no .received")
            return
        }
        #expect(message.text == text)
        #expect(message.body == Data(text.utf8))
        #expect(!message.isEncrypted && message.senderMessageID == nil)
        #expect(message.contentType.hasPrefix("text/plain"))
        await a.stop()
        await b.stop()
    }

    @Test(.enabled(if: server != nil, serverNote))
    func aBodyOverTheUDPCapIsRefusedAndNothingArrives() async throws {
        let server = try #require(server)
        let (userA, userB) = liveUsers(server, tag: "big")
        let a = try await Phone.register(account(userA, server), media: .custom)
        let b = try await Phone.register(account(userB, server), media: .custom)

        await #expect(throws: PhoneError.invalidArgument) {
            try await a.sendMessage(to: userB.name, contentType: "text/plain", body: Data(repeating: 65, count: 1301))
        }
        #expect(await next(b.messages, seconds: 0.5) == nil)
        await a.stop()
        await b.stop()
    }

    // Needs no server: nothing answers on this port.
    @Test func sendingBeforeTheRegistrationIsNotRegistered() async throws {
        // Nothing answers on this port, so the phone never registers.
        let phone = try Phone(
            account: Phone.Account(user: "msgnotreg", password: "x", domain: "127.0.0.1", port: 9), media: .custom)
        await #expect(throws: PhoneError.notRegistered) {
            try await phone.sendMessage(to: "1002", contentType: "text/plain", body: Data("x".utf8))
        }
        await phone.stop()
    }

    @Test(.enabled(if: server != nil, serverNote))
    func sendingAfterStopIsStopped() async throws {
        let server = try #require(server)
        let (userA, _) = liveUsers(server, tag: "stopped")
        let a = try await Phone.register(account(userA, server), media: .custom)
        await a.stop()
        await #expect(throws: PhoneError.stopped) {
            try await a.sendMessage(to: "1002", contentType: "text/plain", body: Data("x".utf8))
        }
    }

    @Test(.enabled(if: server != nil, serverNote))
    func aListedContentTypeArrivesByteExact() async throws {
        let server = try #require(server)
        let (userA, userB) = liveUsers(server, tag: "types")
        let a = try await Phone.register(account(userA, server), media: .custom)
        let b = try await Phone.register(
            account(userB, server), media: .custom, messageTypes: ["text/plain", "application/json"])
        let json = Data(#"{"n":1,"ключ":"значення"}"#.utf8)

        _ = try await a.sendMessage(to: userB.name, contentType: "application/json", body: json)
        guard case .received(let message) = await next(b.messages) else {
            Issue.record("B raised no .received")
            return
        }
        #expect(message.body == json && message.contentType == "application/json")
        #expect(message.text == nil && !message.isEncrypted)
        await a.stop()
        await b.stop()
    }

    /// The far end refuses a type that is not in its list, and raises no event.
    @Test(.enabled(if: server != nil, serverNote))
    func theDefaultListRaisesNoEventForAnotherType() async throws {
        let server = try #require(server)
        let (userA, userB) = liveUsers(server, tag: "default")
        let a = try await Phone.register(account(userA, server), media: .custom)
        let b = try await Phone.register(account(userB, server), media: .custom)

        await #expect(throws: MessageFailure.self) {
            try await a.sendMessage(to: userB.name, contentType: "application/json", body: Data("{}".utf8))
        }
        #expect(await next(b.messages, seconds: 0.5) == nil)
        await a.stop()
        await b.stop()
    }

    // MARK: On a fake Core

    @Test func aFailedOutcomeCarriesItsIdStatusAndReason() async throws {
        let core = FakeCore()
        let phone = Phone(core: core)
        let sending = Task { try await phone.sendMessage(to: "1002", contentType: "text/plain", body: Data("x".utf8)) }
        await settle { !sendMessageCommands(core).isEmpty }
        core.send(.messageFailed(id: 1, status: 404, reason: "Not Found"))
        do {
            _ = try await valueOf(sending)
            Issue.record("sendMessage returned")
        } catch let failure as MessageFailure {
            #expect(failure == MessageFailure(id: MessageID(rawValue: 1), status: 404, reason: "Not Found"))
        }
        await phone.stop()
    }

    @Test func eachAwaitGetsItsOwnOutcomeWhateverTheOrder() async throws {
        let core = FakeCore()
        let phone = Phone(core: core)
        let bodies = (1...3).map { Data("m\($0)".utf8) }
        let sends = bodies.map { body in
            Task { try await phone.sendMessage(to: "1002", contentType: "text/plain", body: body) }
        }
        await settle { sendMessageCommands(core).count == 3 }
        // The outcomes come in the reverse order of the ids; the second one is a refusal.
        let ids = bodies.map { core.sentMessageID(body: $0) }
        for (index, id) in ids.enumerated().reversed() {
            let id = try #require(id)
            core.send(index == 1 ? .messageFailed(id: id, status: 486, reason: "Busy") : .messageSent(id: id, status: 200 + index))
        }
        for (index, send) in sends.enumerated() {
            let id = MessageID(rawValue: try #require(ids[index]))
            if index == 1 {
                await #expect(throws: MessageFailure(id: id, status: 486, reason: "Busy")) { try await send.value }
            } else {
                #expect(try await send.value == MessageReceipt(id: id, status: 200 + index))
            }
        }
        await phone.stop()
    }

    @Test func anOutcomeThatArrivesBeforeItsIdIsKept() async throws {
        let core = FakeCore()
        let phone = Phone(core: core)
        let outcomes = phone.messageOutcomes
        // The outcome is on the phone's queue and stored before the Core call has returned the id.
        core.onSendMessage { id in
            core.send(.messageSent(id: id, status: 202))
            for _ in 0..<6000 where !outcomes.holdsOutcome(for: MessageID(rawValue: id)) { Thread.sleep(forTimeInterval: 0.005) }
        }
        let receipt = try await phone.sendMessage(to: "1002", contentType: "text/plain", body: Data("x".utf8))
        #expect(receipt == MessageReceipt(id: MessageID(rawValue: 1), status: 202))
        await phone.stop()
    }

    @Test func anAwaitStillPendingAtStopFailsWithoutAStatus() async throws {
        let core = FakeCore()
        let phone = Phone(core: core)
        let sending = Task { try await phone.sendMessage(to: "1002", contentType: "text/plain", body: Data("x".utf8)) }
        await settle { !sendMessageCommands(core).isEmpty }
        await phone.stop()
        await #expect(throws: MessageFailure(id: MessageID(rawValue: 1), status: nil, reason: "the phone stopped")) {
            try await valueOf(sending)
        }
    }

    @Test func aNulInTheTargetOrTheContentTypeIsRefusedBeforeTheCore() async throws {
        let core = FakeCore()
        let phone = Phone(core: core)
        await #expect(throws: PhoneError.invalidArgument) {
            try await phone.sendMessage(to: "12\u{0}02", contentType: "text/plain", body: Data("x".utf8))
        }
        await #expect(throws: PhoneError.invalidArgument) {
            try await phone.sendMessage(to: "1202", contentType: "text/pl\u{0}ain", body: Data("x".utf8))
        }
        #expect(sendMessageCommands(core).isEmpty)
        await phone.stop()
    }

    @Test func aReceivedMessageGoesToMessagesAndToTheUpdateAndTheStreamEndsAtStop() async throws {
        let core = FakeCore()
        let phone = Phone(core: core)
        var updates: [MessageEvent] = []
        phone.onUpdate = { if case .message(let event) = $0 { updates.append(event) } }
        core.send(.messageReceived(body: Data("hi".utf8), displayName: "Ann"))

        guard case .received(let message) = await next(phone.messages) else {
            Issue.record("no .received")
            return
        }
        #expect(message.from == "sip:1002@host" && message.displayName == "Ann" && message.text == "hi")
        #expect(updates == [.received(message)])

        await phone.stop()
        #expect(await read(phone.messages) == .ended)
    }

    @Test func aCancelledWaiterThrowsAndItsLateOutcomeIsNotKept() async throws {
        let outcomes = MessageOutcomes()
        let early = MessageID(rawValue: 1), parked = MessageID(rawValue: 2)
        // Cancelled before it asks: it never parks.
        let before = Task {
            while !Task.isCancelled { await Task.yield() }
            return try await outcomes.outcome(of: early)
        }
        before.cancel()
        await #expect(throws: CancellationError.self) { try await before.value }
        // Cancelled while it waits.
        let waiting = Task { try await outcomes.outcome(of: parked) }
        await Task.yield()
        waiting.cancel()
        await #expect(throws: CancellationError.self) { try await waiting.value }
        // The Core still sends each outcome; nothing is held for a waiter that is gone.
        outcomes.settle(early, .success(MessageReceipt(id: early, status: 200)))
        outcomes.settle(parked, .success(MessageReceipt(id: parked, status: 200)))
        #expect(!outcomes.holdsOutcome(for: early) && !outcomes.holdsOutcome(for: parked))
    }

    @Test func aWaiterOfAPhoneThatStoppedWithoutAFailureEventStillFails() async throws {
        let core = FakeCore()
        core.failsOpenMessagesAtStop = false
        let phone = Phone(core: core)
        let sending = Task { try await phone.sendMessage(to: "1002", contentType: "text/plain", body: Data("x".utf8)) }
        await settle { !sendMessageCommands(core).isEmpty }
        await phone.stop()
        await #expect(throws: MessageFailure(id: MessageID(rawValue: 1), status: nil, reason: "the phone stopped")) {
            try await valueOf(sending)
        }
    }

    @Test func aMessageIsDescribedByItsLengthAlone() {
        let message = IncomingMessage(
            from: "sip:1002@host", displayName: nil, contentType: "text/plain", body: Data("secret words".utf8), date: nil,
            isEncrypted: false, senderMessageID: nil)
        for shown in [message.description, message.debugDescription, "\(message)", "\(MessageEvent.received(message))"] {
            #expect(shown.contains("12 bytes") && !shown.contains("secret"))
        }
        let binary = IncomingMessage(
            from: "x", displayName: nil, contentType: "application/octet-stream", body: Data([0xFF]), date: nil,
            isEncrypted: false, senderMessageID: nil)
        #expect(binary.text == nil)
        // `dump` and the debugger read the mirror: it shows the length too.
        var dumped = ""
        dump(message, to: &dumped)
        dump(MessageEvent.received(message), to: &dumped)
        #expect(dumped.contains("12") && !dumped.contains("secret") && !dumped.contains("115"))
    }

    @Test func aMessageTypeWithACommaIsRefusedAtStart() {
        let account = Phone.Account(user: "1", password: "x", domain: "127.0.0.1", port: 9)
        #expect(throws: PhoneError.invalidArgument) { try Phone(account: account, messageTypes: ["text/plain,text/html"]) }
    }
}
