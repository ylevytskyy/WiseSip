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
        TestServer.User(name: "kc\(tag)a", password: server.a.password),
        TestServer.User(name: "kc\(tag)b", password: server.b.password)
    )
}

private func account(_ user: TestServer.User, _ server: TestServer) -> Phone.Account {
    Phone.Account(user: user.name, password: user.password, domain: server.host, port: server.port)
}

private func freshKey() -> Data { Data((0..<32).map { _ in UInt8.random(in: 0...255) }) }

/// What the app's save closure was given, in order. With a `gate` each save waits (up to 20 s) for it to be signalled, then
/// signals it again so later saves pass, and notes whether it was signalled in time.
private final class Saved: @unchecked Sendable {
    private let lock = NSLock()
    private var blobs: [Data] = []
    private let gate: DispatchSemaphore?
    private var sawGate: [Bool] = []
    private var entered = false
    init(gate: DispatchSemaphore? = nil) { self.gate = gate }
    var gateWasOpen: [Bool] { lock.withLock { sawGate } }
    /// A save has begun (and is waiting at the gate, if there is one).
    var hasEntered: Bool { lock.withLock { entered } }
    var count: Int { lock.withLock { blobs.count } }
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
    func wait(seconds: Double = 30, where matches: @Sendable (MessageEvent) -> Bool) async -> MessageEvent? {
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

@Sendable private func trusted(_ event: MessageEvent) -> (peer: String, number: String)? {
    if case .trusted(let peer, let number) = event { return (peer, number) }
    return nil
}

@Sendable private func keyChanged(_ event: MessageEvent) -> (peer: String, number: String)? {
    if case .keyChanged(let peer, let number) = event { return (peer, number) }
    return nil
}

@Sendable private func undecryptable(_ event: MessageEvent) -> String? {
    if case .undecryptable(let peer) = event { return peer }
    return nil
}

/// `task`'s value, or `CancellationError` when it has not finished in `seconds`: a send whose outcome never comes fails the test
/// instead of hanging it.
private func bounded<T: Sendable>(_ task: Task<T, any Error>, seconds: Double = 30) async throws -> T {
    let watchdog = Task {
        try? await Task.sleep(for: .seconds(seconds))
        task.cancel()
    }
    defer { watchdog.cancel() }
    return try await task.value
}

@MainActor private func sendText(_ phone: Phone, to peer: String, _ text: String) async throws -> MessageReceipt {
    try await bounded(Task { try await phone.sendMessage(to: peer, text: text) })
}

/// Calls `body` with a built event of `kind`; every pointer of it is valid in `body` only.
private func withEvent(
    kind: Int32, from: String?, safetyNumber: String?, _ body: (UnsafePointer<WsEvent>) -> Void
) {
    var registration = WsRegistration()
    var event = WsEvent()
    event.struct_size = UInt32(MemoryLayout<WsEvent>.size)
    event.kind = kind
    withUnsafePointer(to: &registration) { registrationPointer in
        event.registration = registrationPointer
        (from ?? "").withCString { fromPointer in
            (safetyNumber ?? "").withCString { numberPointer in
                event.from = from == nil ? nil : fromPointer
                event.safety_number = safetyNumber == nil ? nil : numberPointer
                withUnsafePointer(to: &event) { body($0) }
            }
        }
    }
}

/// A safety number as the Core writes it: 12 groups of 5 digits.
private let someNumber = "12345 67890 12345 67890 12345 67890 12345 67890 12345 67890 12345 67890"

/// A and B talk for the first time: B has the text, both are told `.trusted`, and each is shown as a peer to the other.
@MainActor private func firstExchange(
    _ a: Phone, _ b: Phone, _ inboxA: Inbox, _ inboxB: Inbox, userA: TestServer.User, userB: TestServer.User, text: String
) async throws {
    let receipt = try await sendText(a, to: userB.name, text)
    #expect((200..<300).contains(receipt.status))
    #expect(await inboxB.wait { received($0)?.text == text } != nil)
    #expect(await inboxA.wait { $0 == .delivered(receipt.id) } != nil)
    #expect(await inboxA.wait { trusted($0)?.peer.hasPrefix(userB.name + "@") == true } != nil)
    #expect(await inboxB.wait { trusted($0)?.peer.hasPrefix(userA.name + "@") == true } != nil)
}

@MainActor @Suite(.serialized, .timeLimit(.minutes(3))) struct KeyChangeTests {
    // MARK: Acceptance 1

    @Test(.enabled(if: server != nil, serverNote))
    func bothSidesShowTheSameSafetyNumberAsTheirTrustedEvent() async throws {
        let server = try #require(server)
        let (userA, userB) = liveUsers(server, tag: "same")
        let a = try await Phone.register(
            account(userA, server), media: .custom, endToEnd: Saved().endToEnd(key: freshKey()))
        let b = try await Phone.register(
            account(userB, server), media: .custom, endToEnd: Saved().endToEnd(key: freshKey()))
        let inboxA = Inbox(a.messages), inboxB = Inbox(b.messages)
        try await firstExchange(a, b, inboxA, inboxB, userA: userA, userB: userB, text: "hello B")

        let atA = try a.safetyNumber(for: userB.name)
        let atB = try b.safetyNumber(for: userA.name)
        #expect(atA == atB)
        #expect(atA.count == 71)
        let trustedAtA = await inboxA.wait { trusted($0) != nil }.flatMap(trusted)
        let trustedAtB = await inboxB.wait { trusted($0) != nil }.flatMap(trusted)
        #expect(trustedAtA?.number == atA)
        #expect(trustedAtB?.number == atB)
        await a.stop()
        await b.stop()
    }

    // MARK: Acceptance 2

    @Test(.enabled(if: server != nil, serverNote))
    func aNewKeyHoldsTheTextUntilTheKeyIsAccepted() async throws {
        let server = try #require(server)
        let (userA, userB) = liveUsers(server, tag: "accept")
        let a = try await Phone.register(
            account(userA, server), media: .custom, endToEnd: Saved().endToEnd(key: freshKey()))
        let b1 = try await Phone.register(
            account(userB, server), media: .custom, endToEnd: Saved().endToEnd(key: freshKey()))
        let inboxA = Inbox(a.messages)
        try await firstExchange(a, b1, inboxA, Inbox(b1.messages), userA: userA, userB: userB, text: "hello B")
        let old = try a.safetyNumber(for: userB.name)
        await b1.stop()

        // B comes back as a new identity: a new key and no saved state.
        let b2 = try await Phone.register(
            account(userB, server), media: .custom, endToEnd: Saved().endToEnd(key: freshKey()))
        let inboxB2 = Inbox(b2.messages)
        let held = "held until A accepts"
        let sendingB2 = Task { try await b2.sendMessage(to: userA.name, text: held) }
        let change = try #require(await inboxA.wait { keyChanged($0) != nil }.flatMap(keyChanged))
        #expect(change.peer.hasPrefix(userB.name + "@"))
        #expect(change.number.count == 71 && change.number != old)
        // Until the decision the old identity is the trusted one, nothing is held out to the app, and A cannot send.
        #expect(try a.safetyNumber(for: userB.name) == old)
        #expect(inboxA.all.contains { received($0)?.text == held } == false)
        await #expect(throws: PhoneError.wrongState) { try await sendText(a, to: userB.name, "not yet") }

        // A number that names no pending identity is refused and leaves the pending one alone.
        var wrong = change.number
        wrong.replaceSubrange(wrong.startIndex...wrong.startIndex, with: wrong.first == "9" ? "1" : "9")
        await #expect(throws: PhoneError.invalidArgument) { try await a.acceptIdentity(of: change.peer, safetyNumber: wrong) }
        try await a.acceptIdentity(of: change.peer, safetyNumber: change.number)

        let heldAtA = await inboxA.wait { received($0)?.text == held }.flatMap(received)
        #expect(heldAtA?.isEncrypted == true)
        let receipt = try await bounded(sendingB2)
        #expect((200..<300).contains(receipt.status))
        #expect(try a.safetyNumber(for: userB.name) == change.number)

        let back = try await sendText(a, to: userB.name, "after the accept")
        #expect((200..<300).contains(back.status))
        #expect(await inboxB2.wait { received($0)?.text == "after the accept" } != nil)
        #expect(await inboxA.wait { $0 == .delivered(back.id) } != nil)
        await a.stop()
        await b2.stop()
    }

    @Test(.enabled(if: server != nil, serverNote))
    func rejectingTheNewKeyDropsTheHeldTextAndKeepsTheOldNumber() async throws {
        let server = try #require(server)
        let (userA, userB) = liveUsers(server, tag: "reject")
        let a = try await Phone.register(
            account(userA, server), media: .custom, endToEnd: Saved().endToEnd(key: freshKey()))
        let b1 = try await Phone.register(
            account(userB, server), media: .custom, endToEnd: Saved().endToEnd(key: freshKey()))
        let inboxA = Inbox(a.messages)
        try await firstExchange(a, b1, inboxA, Inbox(b1.messages), userA: userA, userB: userB, text: "hello B")
        let old = try a.safetyNumber(for: userB.name)
        await b1.stop()

        let b2 = try await Phone.register(
            account(userB, server), media: .custom, endToEnd: Saved().endToEnd(key: freshKey()))
        let held = "dropped on reject"
        let sendingB2 = Task { try await b2.sendMessage(to: userA.name, text: held) }
        let change = try #require(await inboxA.wait { keyChanged($0) != nil }.flatMap(keyChanged))
        #expect(change.number != old)

        // The bare user, as the app may name the peer.
        try await a.rejectIdentity(of: userB.name, safetyNumber: change.number)
        #expect(try a.safetyNumber(for: userB.name) == old)
        // The held text is dropped, not raised. This is a negative wait: the Core raises held texts after the decision's state
        // change is saved, so they are not guaranteed to be out when the call returns, and under heavy load the window could
        // pass for the wrong reason.
        #expect(await inboxA.wait(seconds: 1) { received($0)?.text == held } == nil)
        // A decision is made once.
        await #expect(throws: PhoneError.invalidArgument) {
            try await a.rejectIdentity(of: userB.name, safetyNumber: change.number)
        }
        _ = try? await bounded(sendingB2)
        await a.stop()
        await b2.stop()
    }

    // MARK: Acceptance 3

    @Test(.enabled(if: server != nil, serverNote))
    func aSafetyNumberThatNamesNoPendingIdentityIsRefused() async throws {
        let server = try #require(server)
        let (userA, userB) = liveUsers(server, tag: "none")
        let a = try await Phone.register(
            account(userA, server), media: .custom, endToEnd: Saved().endToEnd(key: freshKey()))
        await #expect(throws: PhoneError.invalidArgument) {
            try await a.acceptIdentity(of: userB.name, safetyNumber: someNumber)
        }
        await #expect(throws: PhoneError.invalidArgument) {
            try await a.rejectIdentity(of: userB.name, safetyNumber: someNumber)
        }
        // A peer that was never trusted has no safety number either.
        #expect(throws: PhoneError.invalidArgument) { try a.safetyNumber(for: userB.name) }
        await a.stop()
    }

    @Test(.enabled(if: server != nil, serverNote))
    func anExportedStateRestartsBothSidesWithoutANewFirstContact() async throws {
        let server = try #require(server)
        let (userA, userB) = liveUsers(server, tag: "export")
        let (keyA, keyB) = (freshKey(), freshKey())
        let a = try await Phone.register(account(userA, server), media: .custom, endToEnd: Saved().endToEnd(key: keyA))
        let b = try await Phone.register(account(userB, server), media: .custom, endToEnd: Saved().endToEnd(key: keyB))
        try await firstExchange(a, b, Inbox(a.messages), Inbox(b.messages), userA: userA, userB: userB, text: "before")
        let number = try a.safetyNumber(for: userB.name)
        let (blobA, blobB) = (try a.exportEndToEndState(), try b.exportEndToEndState())
        #expect(!blobA.isEmpty && !blobB.isEmpty)
        await a.stop()
        await b.stop()

        let a2 = try await Phone.register(
            account(userA, server), media: .custom, endToEnd: Saved().endToEnd(key: keyA, state: blobA))
        let b2 = try await Phone.register(
            account(userB, server), media: .custom, endToEnd: Saved().endToEnd(key: keyB, state: blobB))
        let inboxA2 = Inbox(a2.messages), inboxB2 = Inbox(b2.messages)
        let toB = try await sendText(a2, to: userB.name, "after the restart")
        #expect(await inboxB2.wait { received($0)?.text == "after the restart" } != nil)
        #expect(await inboxA2.wait { $0 == .delivered(toB.id) } != nil)
        let toA = try await sendText(b2, to: userA.name, "and back")
        #expect(await inboxA2.wait { received($0)?.text == "and back" } != nil)
        #expect(await inboxB2.wait { $0 == .delivered(toA.id) } != nil)

        // Both phones are new objects with new inboxes: whatever they raised, they raised after the restart.
        for inbox in [inboxA2, inboxB2] {
            #expect(inbox.all.contains { trusted($0) != nil || keyChanged($0) != nil } == false)
        }
        #expect(try a2.safetyNumber(for: userB.name) == number)
        await a2.stop()
        await b2.stop()
    }

    /// The Core says how many bytes it needs when the first buffer is too small; the phone asks again.
    @Test(.enabled(if: server != nil, serverNote))
    func anExportThatNeedsMoreRoomThanTheFirstBufferStillGivesAStateThatRestarts() async throws {
        let server = try #require(server)
        let (userA, userB) = liveUsers(server, tag: "small")
        let (keyA, keyB) = (freshKey(), freshKey())
        let a = try await Phone.register(account(userA, server), media: .custom, endToEnd: Saved().endToEnd(key: keyA))
        let b = try await Phone.register(account(userB, server), media: .custom, endToEnd: Saved().endToEnd(key: keyB))
        let inboxB = Inbox(b.messages)
        try await firstExchange(a, b, Inbox(a.messages), inboxB, userA: userA, userB: userB, text: "before")
        let blob = try a.exportEndToEndState(startingCapacity: 16)
        #expect(blob.count > 16)
        await a.stop()

        let a2 = try await Phone.register(
            account(userA, server), media: .custom, endToEnd: Saved().endToEnd(key: keyA, state: blob))
        let inboxA2 = Inbox(a2.messages)
        let toB = try await sendText(a2, to: userB.name, "after the small export")
        #expect(await inboxB.wait { received($0)?.text == "after the small export" } != nil)
        #expect(await inboxA2.wait { $0 == .delivered(toB.id) } != nil)
        #expect(inboxA2.all.contains { trusted($0) != nil || keyChanged($0) != nil } == false)
        await a2.stop()
        await b.stop()
    }

    // MARK: The main actor and the save closure

    /// `safetyNumber(for:)` and `exportEndToEndState()` are synchronous and the Core makes them wait for a state change whose save
    /// closure is running. The closure here is held until a task off the main actor lets it go, while the main actor is inside
    /// the Core call: the call returns only because the closure never waits for the main actor. (A deadlock ends after the
    /// closure's own 20 s wait and fails the test through `gateWasOpen`.)
    @Test(.enabled(if: server != nil, serverNote))
    func aSynchronousCallOnTheMainActorWaitsForARunningSaveWithoutDeadlock() async throws {
        let server = try #require(server)
        let (userA, userB) = liveUsers(server, tag: "wait")
        let released = DispatchSemaphore(value: 0)
        let saved = Saved(gate: released)
        let a = try await Phone.register(account(userA, server), media: .custom, endToEnd: saved.endToEnd(key: freshKey()))
        let b = try await Phone.register(
            account(userB, server), media: .custom, endToEnd: Saved().endToEnd(key: freshKey()))
        let calling = NSLock()
        nonisolated(unsafe) var mainIsCalling = false
        nonisolated(unsafe) var didRelease = false
        // Off the main actor: lets the save go once the main actor has begun its call (and a little after).
        let releaser = Task.detached {
            for _ in 0..<12000 where !calling.withLock({ mainIsCalling }) { try? await Task.sleep(for: .milliseconds(5)) }
            try? await Task.sleep(for: .milliseconds(300))
            calling.withLock { didRelease = true }
            released.signal()
        }
        let sending = Task { try await sendText(a, to: userB.name, "state in flight") }
        for _ in 0..<12000 where !saved.hasEntered { try await Task.sleep(for: .milliseconds(5)) }
        #expect(saved.hasEntered)
        let before = saved.count
        calling.withLock { mainIsCalling = true }
        // The main actor is inside the Core now, and a save is running.
        let blob = try a.exportEndToEndState()
        let afterExport = saved.count
        // The save could only return once the off-main task had let it go: the export came back after that, so it waited.
        let releasedWhenExportReturned = calling.withLock { didRelease }
        _ = try? a.safetyNumber(for: userB.name)
        _ = await releaser.value
        let receipt = try await bounded(sending, seconds: 60)

        #expect(!blob.isEmpty)
        #expect((200..<300).contains(receipt.status))
        #expect(!saved.gateWasOpen.isEmpty && !saved.gateWasOpen.contains(false), "the save waited for the main actor")
        #expect(afterExport > before, "the export did not wait for the running save")
        #expect(releasedWhenExportReturned, "the export returned while the save was still held")
        await a.stop()
        await b.stop()
    }

    // MARK: Events on a fake Core

    @Test func trustedKeyChangedAndUndecryptableAreRaisedInOrderOnMessagesAndTheUpdate() async throws {
        let core = FakeCore()
        let phone = Phone(core: core, endToEnd: Saved().endToEnd(key: freshKey()))
        var updates: [MessageEvent] = []
        phone.onUpdate = { if case .message(let event) = $0 { updates.append(event) } }
        let inbox = Inbox(phone.messages)
        core.send(.e2eTrusted(from: "1002@host", safetyNumber: someNumber))
        core.send(.e2eKeyChanged(from: "1003@host", safetyNumber: someNumber + "x"))
        core.send(.e2eUndecryptable(from: "1004@host"))
        _ = await inbox.wait { undecryptable($0) != nil }
        let expected: [MessageEvent] = [
            .trusted(peer: "1002@host", safetyNumber: someNumber),
            .keyChanged(peer: "1003@host", safetyNumber: someNumber + "x"),
            .undecryptable(peer: "1004@host"),
        ]
        #expect(inbox.all == expected)
        #expect(updates == expected)
        await phone.stop()
    }

    @Test func theCoresPeerAndSafetyNumberReachThePhoneThroughDispatch() async throws {
        let (stream, continuation) = AsyncStream<CoreInput>.makeStream()
        let box = CallbackBox(continuation: continuation) { _ in }
        withEvent(kind: 11, from: "1002@host", safetyNumber: someNumber) { CoreBridge.dispatch($0, to: box) }
        withEvent(kind: 12, from: "1003@host", safetyNumber: someNumber) { CoreBridge.dispatch($0, to: box) }
        withEvent(kind: 13, from: "1004@host", safetyNumber: nil) { CoreBridge.dispatch($0, to: box) }
        continuation.finish()
        var seen: [CoreEvent] = []
        for await input in stream { if case .event(let event) = input { seen.append(event) } }
        #expect(seen.map(\.kind) == [.e2eTrusted, .e2eKeyChanged, .e2eUndecryptable])
        #expect(seen.map(\.from) == ["1002@host", "1003@host", "1004@host"])
        #expect(seen.map(\.safetyNumber) == [someNumber, someNumber, nil])
    }

    // MARK: Commands on a fake Core

    @Test func aDecisionRunsOffTheMainActorAndReachesTheCoreWithItsArguments() async throws {
        let core = FakeCore()
        let phone = Phone(core: core, endToEnd: Saved().endToEnd(key: freshKey()))
        core.send(.e2eKeyChanged(from: "1002@host", safetyNumber: someNumber))
        core.send(.e2eKeyChanged(from: "1003@host", safetyNumber: someNumber))
        // Each decision waits (as the Core waits for the app's save) until a task of the main actor has run: a call made on
        // the main actor itself could never let it.
        let probeRan = DispatchSemaphore(value: 0)
        let lock = NSLock()
        nonisolated(unsafe) var opened: [Bool] = []
        core.onE2EDecision {
            let ok = probeRan.wait(timeout: .now() + 20) == .success
            lock.withLock { opened.append(ok) }
        }
        let probes = [Task { @MainActor in _ = probeRan.signal() }, Task { @MainActor in _ = probeRan.signal() }]
        try await phone.acceptIdentity(of: "1002@host", safetyNumber: someNumber)
        try await phone.rejectIdentity(of: "1003@host", safetyNumber: someNumber)
        for probe in probes { await probe.value }
        #expect(lock.withLock { opened } == [true, true])
        #expect(core.decisionsRanOnMain == [false, false])
        #expect(
            core.commands == [
                .e2eAccept("1002@host", safetyNumber: someNumber), .e2eReject("1003@host", safetyNumber: someNumber),
            ])
        await phone.stop()
    }

    @Test func theCoresRefusalsReachTheCallerAsTheyAre() async throws {
        let core = FakeCore()
        let phone = Phone(core: core, endToEnd: Saved().endToEnd(key: freshKey()))
        // A safety number that names no pending identity (the fake knows only what a key change told it).
        await #expect(throws: PhoneError.invalidArgument) {
            try await phone.acceptIdentity(of: "1002@host", safetyNumber: someNumber)
        }
        core.send(.e2eKeyChanged(from: "1002@host", safetyNumber: someNumber))
        // Spaces do not matter to the Core; digits do.
        await #expect(throws: PhoneError.invalidArgument) {
            try await phone.rejectIdentity(of: "1002@host", safetyNumber: "99999" + someNumber.dropFirst(5))
        }
        try await phone.acceptIdentity(of: "1002@host", safetyNumber: someNumber.replacingOccurrences(of: " ", with: ""))
        // The decision spent it.
        await #expect(throws: PhoneError.invalidArgument) {
            try await phone.acceptIdentity(of: "1002@host", safetyNumber: someNumber)
        }
        for refusal in [PhoneError.notRegistered, .inCallback, .wrongState] {
            core.refuseCommands(with: refusal)
            await #expect(throws: refusal) { try await phone.acceptIdentity(of: "1002@host", safetyNumber: someNumber) }
            await #expect(throws: refusal) { try await phone.rejectIdentity(of: "1002@host", safetyNumber: someNumber) }
            #expect(throws: refusal) { try phone.safetyNumber(for: "1002@host") }
            #expect(throws: refusal) { try phone.exportEndToEndState() }
        }
        core.refuseCommands(with: nil)
        await phone.stop()
        await #expect(throws: PhoneError.stopped) { try await phone.acceptIdentity(of: "1002@host", safetyNumber: someNumber) }
        #expect(throws: PhoneError.stopped) { try phone.safetyNumber(for: "1002@host") }
        #expect(throws: PhoneError.stopped) { try phone.exportEndToEndState() }
    }

    @Test func theSafetyNumberAndTheStateComeStraightFromTheCore() async throws {
        let core = FakeCore()
        let phone = Phone(core: core, endToEnd: Saved().endToEnd(key: freshKey()))
        core.trust(peer: "1002", safetyNumber: someNumber)
        core.exportedState = Data([9, 8, 7, 6])
        #expect(try phone.safetyNumber(for: "1002") == someNumber)
        #expect(throws: PhoneError.invalidArgument) { try phone.safetyNumber(for: "1003") }
        #expect(try phone.exportEndToEndState() == Data([9, 8, 7, 6]))
        #expect(core.commands == [.e2eSafetyNumber("1002"), .e2eSafetyNumber("1003"), .e2eExport])
        await phone.stop()
    }

    @Test func aPhoneWithoutEndToEndRefusesEveryCallAndTheCoreIsNotCalled() async throws {
        let core = FakeCore()
        let phone = Phone(core: core)
        await #expect(throws: PhoneError.wrongState) { try await phone.acceptIdentity(of: "1002", safetyNumber: someNumber) }
        await #expect(throws: PhoneError.wrongState) { try await phone.rejectIdentity(of: "1002", safetyNumber: someNumber) }
        #expect(throws: PhoneError.wrongState) { try phone.safetyNumber(for: "1002") }
        #expect(throws: PhoneError.wrongState) { try phone.exportEndToEndState() }
        #expect(core.commands.isEmpty)
        await phone.stop()
    }

    @Test func aNulInAPeerOrASafetyNumberIsRefusedBeforeTheCore() async throws {
        let core = FakeCore()
        let phone = Phone(core: core, endToEnd: Saved().endToEnd(key: freshKey()))
        await #expect(throws: PhoneError.invalidArgument) { try await phone.acceptIdentity(of: "10\u{0}2", safetyNumber: someNumber) }
        await #expect(throws: PhoneError.invalidArgument) { try await phone.acceptIdentity(of: "1002", safetyNumber: "1\u{0}2") }
        await #expect(throws: PhoneError.invalidArgument) { try await phone.rejectIdentity(of: "10\u{0}2", safetyNumber: someNumber) }
        await #expect(throws: PhoneError.invalidArgument) { try await phone.rejectIdentity(of: "1002", safetyNumber: "1\u{0}2") }
        #expect(throws: PhoneError.invalidArgument) { try phone.safetyNumber(for: "10\u{0}2") }
        #expect(core.commands.isEmpty)
        await phone.stop()
    }
}
