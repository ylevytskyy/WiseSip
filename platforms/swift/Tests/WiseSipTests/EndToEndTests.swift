import CWiseSip
import Foundation
import Testing

@testable import WiseSip

private let server = TestServer.current
private let serverNote: Comment = "run through scripts/with-testproxy.sh to set WISESIP_TEST_SERVER"

/// Two users for the live tests (the test proxy takes any name; the PBX has only its two accounts).
private func liveUsers(_ server: TestServer, tag: String) -> (TestServer.User, TestServer.User) {
    guard server.kind == "testproxy" else { return (server.a, server.b) }
    return (
        TestServer.User(name: "e2e\(tag)a", password: server.a.password),
        TestServer.User(name: "e2e\(tag)b", password: server.b.password)
    )
}

private func account(_ user: TestServer.User, _ server: TestServer) -> Phone.Account {
    Phone.Account(user: user.name, password: user.password, domain: server.host, port: server.port)
}

private func freshKey() -> Data { Data((0..<32).map { _ in UInt8.random(in: 0...255) }) }

/// What the app's `save` closure was given, in order; `delay` makes each call slow, as an app that writes a file can be.
private final class Saved: @unchecked Sendable {
    private let lock = NSLock()
    private var blobs: [Data] = []
    /// When set, each save waits (up to 20 s) for this to be signalled, then signals it again so later saves pass, and notes
    /// whether it was signalled in time. Nothing here depends on how fast the machine is: it only waits for a task to run.
    let gate: DispatchSemaphore?
    private var sawGate: [Bool] = []
    init(gate: DispatchSemaphore? = nil) { self.gate = gate }
    /// For each save that waited: was the gate signalled before the wait ended?
    var gateWasOpen: [Bool] { lock.withLock { sawGate } }
    private var entered = false
    /// A save has begun (and is waiting at the gate, if there is one).
    var hasEntered: Bool { lock.withLock { entered } }
    var count: Int { lock.withLock { blobs.count } }
    var last: Data? { lock.withLock { blobs.last } }
    var all: [Data] { lock.withLock { blobs } }
    func endToEnd(key: Data, state: Data? = nil) -> EndToEnd {
        EndToEnd(key: key, state: state) { [self] blob in
            var open: Bool?
            lock.withLock { entered = true }
            if let gate {
                open = gate.wait(timeout: .now() + 20) == .success
                if open == true { gate.signal() }
            }
            lock.withLock {
                blobs.append(blob)
                if let open { sawGate.append(open) }
            }
        }
    }
}

/// Drains a phone's `messages` into a list, so a test can wait for an event and look at all of them.
private final class Inbox: @unchecked Sendable {
    private let lock = NSLock()
    private var events: [MessageEvent] = []
    private var task: Task<Void, Never>?
    init(_ stream: AsyncStream<MessageEvent>) {
        task = Task { [self] in
            for await event in stream { lock.withLock { events.append(event) } }
        }
    }
    deinit { task?.cancel() }
    var all: [MessageEvent] { lock.withLock { events } }
    /// The first event, from the start, that `matches`; nil when none comes within `seconds`.
    func wait(seconds: Double = 20, where matches: @Sendable (MessageEvent) -> Bool) async -> MessageEvent? {
        let end = Date().addingTimeInterval(seconds)
        while Date() < end {
            if let found = all.first(where: matches) { return found }
            try? await Task.sleep(for: .milliseconds(5))
        }
        return nil
    }
}

@Sendable private func received(_ event: MessageEvent) -> IncomingMessage? {
    if case .received(let message) = event { return message }
    return nil
}

/// `task`'s value, or `CancellationError` when it has not finished in `seconds`: a send whose outcome never comes fails the test
/// instead of hanging it (the suite's time limit does not stop a waiting send).
private func bounded<T: Sendable>(_ task: Task<T, any Error>, seconds: Double = 30) async throws -> T {
    let watchdog = Task {
        try? await Task.sleep(for: .seconds(seconds))
        task.cancel()
    }
    defer { watchdog.cancel() }
    return try await task.value
}

/// `phone.sendMessage(to:text:)` that cannot hang.
@MainActor private func sendText(_ phone: Phone, to peer: String, _ text: String) async throws -> MessageReceipt {
    try await bounded(Task { try await phone.sendMessage(to: peer, text: text) })
}

@MainActor private func settle(attempts: Int = 6000, _ until: @MainActor () -> Bool) async {
    for _ in 0..<attempts {
        if until() { return }
        try? await Task.sleep(for: .milliseconds(5))
    }
}

private func e2eCommands(_ core: FakeCore) -> [FakeCore.Command] {
    core.commands.filter { if case .e2eSendText = $0 { true } else { false } }
}

/// Calls `body` with a built event of `kind`; every pointer of it is valid in `body` only.
private func withEvent(kind: Int32, body bytes: [UInt8], _ body: (UnsafePointer<WsEvent>) -> Void) {
    var registration = WsRegistration()
    var event = WsEvent()
    event.struct_size = UInt32(MemoryLayout<WsEvent>.size)
    event.kind = kind
    withUnsafePointer(to: &registration) { registrationPointer in
        event.registration = registrationPointer
        // An empty body still has a non-NULL pointer, as the Core gives it.
        let padded = bytes.isEmpty ? [0] : bytes
        padded.withUnsafeBufferPointer { buffer in
            event.body = buffer.baseAddress
            event.body_len = bytes.count
            withUnsafePointer(to: &event) { body($0) }
        }
    }
}

@MainActor @Suite(.serialized, .timeLimit(.minutes(1))) struct EndToEndTests {
    // MARK: Acceptance 1 — on the test proxy

    @Test(.enabled(if: server != nil, serverNote))
    func aTextAndItsReplyArriveEncryptedAndDelivered() async throws {
        let server = try #require(server)
        let (userA, userB) = liveUsers(server, tag: "talk")
        let a = try await Phone.register(
            account(userA, server), media: .custom, endToEnd: Saved().endToEnd(key: freshKey()))
        let b = try await Phone.register(
            account(userB, server), media: .custom, endToEnd: Saved().endToEnd(key: freshKey()))
        let inboxA = Inbox(a.messages), inboxB = Inbox(b.messages)

        let text = "Привіт 👋"
        let toB = try await sendText(a, to: userB.name, text)
        #expect((200..<300).contains(toB.status))
        let atB = await inboxB.wait { received($0) != nil }.flatMap(received)
        #expect(atB?.text == text && atB?.isEncrypted == true)
        #expect(atB?.senderMessageID != nil)
        #expect(await inboxA.wait { $0 == .delivered(toB.id) } != nil)

        let reply = "Вітаю, B ✅"
        let toA = try await sendText(b, to: userA.name, reply)
        #expect((200..<300).contains(toA.status))
        let atA = await inboxA.wait { received($0) != nil }.flatMap(received)
        #expect(atA?.text == reply && atA?.isEncrypted == true)
        #expect(await inboxB.wait { $0 == .delivered(toA.id) } != nil)
        await a.stop()
        await b.stop()
    }

    // MARK: Acceptance 2

    @Test func saveRunsOnceWithTheExactBodyBeforeTheEventIsYielded() async throws {
        let (stream, continuation) = AsyncStream<CoreInput>.makeStream()
        let yielded = NSLock()
        nonisolated(unsafe) var seen = false
        nonisolated(unsafe) var saves: [Data] = []
        nonisolated(unsafe) var seenWhenSaved: [Bool] = []
        let box = CallbackBox(continuation: continuation) { blob in
            // A reader that already has the event would have raised `seen` by now.
            Thread.sleep(forTimeInterval: 0.15)
            yielded.withLock {
                saves.append(blob)
                seenWhenSaved.append(seen)
            }
        }
        // Off the main actor, which the test body holds while it dispatches.
        let reader = Task.detached {
            for await input in stream {
                if case .event(let event) = input, event.kind == .e2eStateChanged { yielded.withLock { seen = true } }
            }
        }
        let state: [UInt8] = [0x00, 0xFF, 0x41, 0x00, 0x7F, 0x10]
        withEvent(kind: 14, body: state) { CoreBridge.dispatch($0, to: box) }
        // When dispatch returns, save has run, once, with exactly the body.
        #expect(yielded.withLock { saves } == [Data(state)])
        #expect(yielded.withLock { seenWhenSaved } == [false])
        // The event is yielded after it.
        for _ in 0..<6000 where !yielded.withLock({ seen }) { try await Task.sleep(for: .milliseconds(5)) }
        #expect(yielded.withLock { seen })
        continuation.finish()
        await reader.value
    }

    @Test func everyStateChangeIsSavedInOrder() async throws {
        let (stream, continuation) = AsyncStream<CoreInput>.makeStream()
        nonisolated(unsafe) var saves: [Data] = []
        let box = CallbackBox(continuation: continuation) { saves.append($0) }
        withEvent(kind: 14, body: [1, 2, 3]) { CoreBridge.dispatch($0, to: box) }
        withEvent(kind: 14, body: [4, 5]) { CoreBridge.dispatch($0, to: box) }
        withEvent(kind: 14, body: [6]) { CoreBridge.dispatch($0, to: box) }
        #expect(saves == [Data([1, 2, 3]), Data([4, 5]), Data([6])])
        continuation.finish()
        _ = stream
    }

    @Test func saveIsNotCalledForOtherEventsOrAnEmptyState() async throws {
        let (stream, continuation) = AsyncStream<CoreInput>.makeStream()
        nonisolated(unsafe) var calls = 0
        let box = CallbackBox(continuation: continuation) { _ in calls += 1 }
        for kind: Int32 in [6, 7, 8, 9, 10, 11, 12, 13] { withEvent(kind: kind, body: [1, 2, 3]) { CoreBridge.dispatch($0, to: box) } }
        withEvent(kind: 14, body: []) { CoreBridge.dispatch($0, to: box) }
        #expect(calls == 0)
        // Every one of them is still yielded, in order.
        continuation.finish()
        var kinds: [CoreEventKind] = []
        for await input in stream { if case .event(let event) = input { kinds.append(event.kind) } }
        #expect(
            kinds == [
                .messageReceived, .e2eText, .e2eSent, .e2eDelivered, .e2eFailed, .e2eTrusted, .e2eKeyChanged,
                .e2eUndecryptable, .e2eStateChanged,
            ])
    }

    @Test(.enabled(if: server != nil, serverNote))
    func aSendHasSavedBeforeItsReceiptAndTheMainActorStaysFree() async throws {
        let server = try #require(server)
        let (userA, userB) = liveUsers(server, tag: "free")
        // Each save, on the Core's thread while the send waits for it, waits for a task of the main actor to have run.
        let probeRan = DispatchSemaphore(value: 0)
        let saved = Saved(gate: probeRan)
        let a = try await Phone.register(account(userA, server), media: .custom, endToEnd: saved.endToEnd(key: freshKey()))
        let b = try await Phone.register(
            account(userB, server), media: .custom, endToEnd: Saved().endToEnd(key: freshKey()))
        let before = saved.count

        let sending = Task { () -> (MessageReceipt, Int) in
            let receipt = try await sendText(a, to: userB.name, "main actor stays free")
            return (receipt, saved.count)
        }
        // A task of the main actor that signals once a save is waiting inside the Core call. If that call ran on the main
        // actor, the task could not run again until the call returned, so the save, which waits for it, would time out.
        let probe = Task { @MainActor in
            for _ in 0..<4000 where !saved.hasEntered { try? await Task.sleep(for: .milliseconds(5)) }
            probeRan.signal()
        }
        _ = await probe.value
        let (receipt, savesAtReceipt) = try await bounded(sending, seconds: 60)

        #expect((200..<300).contains(receipt.status))
        #expect(!saved.gateWasOpen.isEmpty && !saved.gateWasOpen.contains(false), "the main actor was blocked during the send")
        #expect(savesAtReceipt > before && (saved.last?.isEmpty == false), "no state was saved before the receipt")
        await a.stop()
        await b.stop()
    }

    // MARK: Acceptance 3

    @Test(.enabled(if: server != nil, serverNote))
    func aPhoneRestartedFromItsLastBlobKeepsTheSession() async throws {
        let server = try #require(server)
        let (userA, userB) = liveUsers(server, tag: "restart")
        let keyA = freshKey()
        let savedA = Saved()
        let a = try await Phone.register(account(userA, server), media: .custom, endToEnd: savedA.endToEnd(key: keyA))
        let b = try await Phone.register(
            account(userB, server), media: .custom, endToEnd: Saved().endToEnd(key: freshKey()))
        let inboxB = Inbox(b.messages)
        let first = try await sendText(a, to: userB.name, "before the restart")
        #expect(await inboxB.wait { received($0)?.text == "before the restart" } != nil)
        let inboxA = Inbox(a.messages)
        #expect(await inboxA.wait { $0 == .delivered(first.id) } != nil)
        await a.stop()
        // Every state change was saved (the first send changes it, and so does the delivery), and the restart uses the newest.
        #expect(savedA.count >= 2, "only \(savedA.count) state saved")
        let blob = try #require(savedA.last)
        #expect(blob != savedA.all.first)

        let again = savedA.endToEnd(key: keyA, state: blob)
        let a2 = try await Phone.register(account(userA, server), media: .custom, endToEnd: again)
        let inboxA2 = Inbox(a2.messages)
        let second = try await sendText(a2, to: userB.name, "after the restart")
        #expect((200..<300).contains(second.status))
        let atB = await inboxB.wait { received($0)?.text == "after the restart" }.flatMap(received)
        #expect(atB?.isEncrypted == true)
        #expect(await inboxA2.wait { $0 == .delivered(second.id) } != nil)
        await a2.stop()
        await b.stop()
    }

    // MARK: Acceptance 4

    @Test func aPhoneWithoutEndToEndRefusesAndTheCoreIsNotCalled() async throws {
        let core = FakeCore()
        let phone = Phone(core: core)
        await #expect(throws: PhoneError.wrongState) { try await phone.sendMessage(to: "1002", text: "hi") }
        #expect(e2eCommands(core).isEmpty)
        await phone.stop()
    }

    @Test func aKeyThatIsNot32BytesFailsTheStart() async throws {
        let account = Phone.Account(user: "1", password: "x", domain: "127.0.0.1", port: 9)
        for length in [0, 16, 31, 33, 64] {
            let saved = Saved()
            let endToEnd = saved.endToEnd(key: Data(repeating: 7, count: length))
            #expect(throws: PhoneError.invalidArgument, "key of \(length) bytes") {
                try Phone(account: account, media: .custom, endToEnd: endToEnd)
            }
            await #expect(throws: PhoneError.invalidArgument, "key of \(length) bytes") {
                _ = try await Phone.register(account, media: .custom, endToEnd: endToEnd)
            }
            #expect(saved.count == 0)
        }
    }

    /// A saved state that is empty has no bytes to point at, so the Core could not tell it from "no state": refused here.
    @Test func anEmptySavedStateFailsTheStart() {
        let account = Phone.Account(user: "1", password: "x", domain: "127.0.0.1", port: 9)
        let endToEnd = Saved().endToEnd(key: freshKey(), state: Data())
        #expect(throws: PhoneError.invalidArgument) { try Phone(account: account, media: .custom, endToEnd: endToEnd) }
    }

    @Test func aNulInThePeerOrTheTextIsRefusedBeforeTheCore() async throws {
        let core = FakeCore()
        let phone = Phone(core: core, endToEnd: Saved().endToEnd(key: freshKey()))
        await #expect(throws: PhoneError.invalidArgument) { try await phone.sendMessage(to: "12\u{0}02", text: "hi") }
        await #expect(throws: PhoneError.invalidArgument) { try await phone.sendMessage(to: "1202", text: "h\u{0}i") }
        #expect(e2eCommands(core).isEmpty)
        await phone.stop()
    }

    @Test(.enabled(if: server != nil, serverNote))
    func aTextOverTheCoresCapIsRefusedAndNothingIsSaved() async throws {
        let server = try #require(server)
        let (userA, userB) = liveUsers(server, tag: "long")
        let saved = Saved()
        let a = try await Phone.register(account(userA, server), media: .custom, endToEnd: saved.endToEnd(key: freshKey()))
        let b = try await Phone.register(
            account(userB, server), media: .custom, endToEnd: Saved().endToEnd(key: freshKey()))
        let inboxB = Inbox(b.messages)
        let before = saved.count
        await #expect(throws: PhoneError.invalidArgument) {
            try await sendText(a, to: userB.name, String(repeating: "x", count: 600))
        }
        #expect(saved.count == before)
        #expect(await inboxB.wait(seconds: 0.5) { _ in true } == nil)
        await a.stop()
        await b.stop()
    }

    @Test func anEncryptedSendStillPendingAtStopFailsWithoutAStatus() async throws {
        let core = FakeCore()
        let phone = Phone(core: core, endToEnd: Saved().endToEnd(key: freshKey()))
        let sending = Task { try await phone.sendMessage(to: "1002", text: "pending") }
        await settle { !e2eCommands(core).isEmpty }
        await phone.stop()
        await #expect(throws: MessageFailure(id: MessageID(rawValue: 1), status: nil, reason: "the phone stopped")) {
            try await bounded(sending)
        }
    }

    /// The real Core sends no failure for a text that waits for a key bundle when the phone stops; the phone fails it itself.
    /// B is a plain phone that accepts the E2E content types but never answers the key request.
    @Test(.enabled(if: server != nil, serverNote))
    func aTextWaitingForAKeyBundleFailsWhenThePhoneStops() async throws {
        let server = try #require(server)
        let (userA, userB) = liveUsers(server, tag: "bundle")
        let a = try await Phone.register(
            account(userA, server), media: .custom, endToEnd: Saved().endToEnd(key: freshKey()))
        let b = try await Phone.register(
            account(userB, server), media: .custom,
            messageTypes: ["text/plain", "application/vnd.wisesip.keys+json", "application/vnd.wisesip.olm"])
        let inboxB = Inbox(b.messages)
        let sending = Task { try await a.sendMessage(to: userB.name, text: "nobody answers") }
        // B has the key request: A's text is now queued for the bundle.
        let request = await inboxB.wait { received($0)?.contentType.contains("keys") == true }
        #expect(request != nil)
        await a.stop()
        do {
            _ = try await bounded(sending, seconds: 10)
            Issue.record("the send returned")
        } catch let failure as MessageFailure {
            #expect(failure.status == nil && failure.reason == "the phone stopped")
        } catch {
            Issue.record("the send ended with \(error), not a MessageFailure")
        }
        await b.stop()
    }

    // MARK: Outcomes and events on a fake Core

    @Test func sentIsAReceiptAndFailedIsAFailureWhateverTheOrder() async throws {
        let core = FakeCore()
        let phone = Phone(core: core, endToEnd: Saved().endToEnd(key: freshKey()))
        let texts = ["one", "two", "three"]
        let sends = texts.map { text in Task { try await phone.sendMessage(to: "1002", text: text) } }
        await settle { e2eCommands(core).count == 3 }
        let ids = texts.map { core.e2eID(text: $0) }
        for (index, id) in ids.enumerated().reversed() {
            let id = try #require(id)
            core.send(
                index == 1 ? .e2eFailed(id: id, status: 486, reason: "Busy") : .e2eSent(id: id, status: 200 + index))
        }
        for (index, send) in sends.enumerated() {
            let id = MessageID(rawValue: try #require(ids[index]))
            if index == 1 {
                await #expect(throws: MessageFailure(id: id, status: 486, reason: "Busy")) { try await bounded(send) }
            } else {
                #expect(try await bounded(send) == MessageReceipt(id: id, status: 200 + index))
            }
        }
        await phone.stop()
    }

    @Test func aFailureWithoutAStatusHasNoStatus() async throws {
        let core = FakeCore()
        let phone = Phone(core: core, endToEnd: Saved().endToEnd(key: freshKey()))
        let sending = Task { try await phone.sendMessage(to: "1002", text: "x") }
        await settle { !e2eCommands(core).isEmpty }
        core.send(.e2eFailed(id: 1, status: 0, reason: "no key"))
        await #expect(throws: MessageFailure(id: MessageID(rawValue: 1), status: nil, reason: "no key")) {
            try await bounded(sending)
        }
        await phone.stop()
    }

    @Test func anOutcomeThatArrivesBeforeItsIdIsKept() async throws {
        let core = FakeCore()
        let phone = Phone(core: core, endToEnd: Saved().endToEnd(key: freshKey()))
        let outcomes = phone.messageOutcomes
        core.onE2ESend { id in
            core.send(.e2eSent(id: id, status: 202))
            for _ in 0..<6000 where !outcomes.holdsOutcome(for: MessageID(rawValue: id), encrypted: true) {
                Thread.sleep(forTimeInterval: 0.005)
            }
        }
        let receipt = try await sendText(phone, to: "1002", "early")
        #expect(receipt == MessageReceipt(id: MessageID(rawValue: 1), status: 202))
        await phone.stop()
    }

    /// The Core counts plain and encrypted ids apart, both from 1: the same number can be open in both at once.
    @Test func aPlainAndAnEncryptedSendWithTheSameIdEachGetTheirOwnOutcome() async throws {
        let core = FakeCore()
        let phone = Phone(core: core, endToEnd: Saved().endToEnd(key: freshKey()))
        let plain = Task { try await phone.sendMessage(to: "1002", contentType: "text/plain", body: Data("p".utf8)) }
        let encrypted = Task { try await phone.sendMessage(to: "1002", text: "e") }
        await settle { core.sentMessageID(body: Data("p".utf8)) != nil && core.e2eID(text: "e") != nil }
        #expect(core.sentMessageID(body: Data("p".utf8)) == 1 && core.e2eID(text: "e") == 1)
        core.send(.e2eFailed(id: 1, status: 403, reason: "encrypted refused"))
        core.send(.messageSent(id: 1, status: 202))
        #expect(try await bounded(plain) == MessageReceipt(id: MessageID(rawValue: 1), status: 202))
        await #expect(throws: MessageFailure(id: MessageID(rawValue: 1), status: 403, reason: "encrypted refused")) {
            try await bounded(encrypted)
        }
        await phone.stop()
    }

    @Test func anEncryptedTextAndItsDeliveryGoToMessagesAndTheUpdate() async throws {
        let core = FakeCore()
        let phone = Phone(core: core, endToEnd: Saved().endToEnd(key: freshKey()))
        var updates: [MessageEvent] = []
        phone.onUpdate = { if case .message(let event) = $0 { updates.append(event) } }
        let inbox = Inbox(phone.messages)
        core.send(.e2eText(senderID: 9, text: "таємне"))
        core.send(.e2eDelivered(id: 4))
        _ = await inbox.wait { $0 == .delivered(MessageID(rawValue: 4)) }

        guard case .received(let message) = inbox.all.first else {
            Issue.record("no .received first")
            return
        }
        #expect(message.text == "таємне" && message.isEncrypted)
        #expect(message.senderMessageID == MessageID(rawValue: 9) && message.from == "1002@host")
        #expect(inbox.all == [.received(message), .delivered(MessageID(rawValue: 4))])
        #expect(updates == inbox.all)
        await phone.stop()
    }

    @Test func aStateChangeRaisesNoMessageEvent() async throws {
        let core = FakeCore()
        let phone = Phone(core: core, endToEnd: Saved().endToEnd(key: freshKey()))
        let inbox = Inbox(phone.messages)
        var state = CoreEvent(kind: .e2eStateChanged, registration: CoreRegistration(state: .registered, expires: 300))
        state.body = Data([1, 2, 3])
        core.send(state)
        core.send(.e2eDelivered(id: 1))
        _ = await inbox.wait { $0 == .delivered(MessageID(rawValue: 1)) }
        #expect(inbox.all == [.delivered(MessageID(rawValue: 1))])
        await phone.stop()
    }

    // MARK: Secrets

    @Test func theKeyAndTheStateShowTheirLengthAlone() {
        let key = Data("SECRETSECRETSECRETSECRETSECRETSE".utf8)
        let state = Data("STATESTATE".utf8)
        let endToEnd = EndToEnd(key: key, state: state) { _ in }
        for shown in [endToEnd.description, endToEnd.debugDescription, "\(endToEnd)"] {
            #expect(shown.contains("key: 32 bytes") && shown.contains("state: 10 bytes"))
            #expect(!shown.contains("SECRET") && !shown.contains("STATE"))
        }
        #expect(EndToEnd(key: key, state: nil) { _ in }.description.contains("state: none"))
        var dumped = ""
        dump(endToEnd, to: &dumped)
        #expect(dumped.contains("32") && dumped.contains("10"))
        #expect(!dumped.contains("SECRET") && !dumped.contains("STATE") && !dumped.contains("83, 69"))
    }

    @Test func theConfigCarriesTheKeyAndTheStateButNotTheSaveClosure() {
        let account = Phone.Account(user: "1", password: "x", domain: "h")
        let key = freshKey(), state = Data([1, 2, 3])
        let config = CoreConfig(account: account, endToEnd: EndToEnd(key: key, state: state) { _ in })
        #expect(config.e2eKey == key && config.e2eState == state)
        let none = CoreConfig(account: account)
        #expect(none.e2eKey == nil && none.e2eState == nil)
    }
}
