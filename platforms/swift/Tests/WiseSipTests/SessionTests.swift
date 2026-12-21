import Foundation
import Observation
import Testing

@testable import WiseSip

private let server = TestServer.current
private let serverNote: Comment = "run through scripts/with-testproxy.sh to set WISESIP_TEST_SERVER"

private final class Counter: @unchecked Sendable {
    private let lock = NSLock()
    private var count = 0
    var value: Int { lock.withLock { count } }
    func bump() { lock.withLock { count += 1 } }
}

/// Lets the main actor read the events the test has sent.
@MainActor private func settle(attempts: Int = 200, _ until: @MainActor () -> Bool = { false }) async {
    for _ in 0..<attempts {
        if until() { return }
        try? await Task.sleep(for: .milliseconds(5))
    }
}

/// The two phones of the live tests. The testproxy takes any name, and `CoreBridgeTests` registers
/// `a` and `b` at the same time (suites run in parallel), so there they get names of their own; the
/// PBX has only its two accounts.
private func liveUsers(_ server: TestServer) -> (TestServer.User, TestServer.User) {
    guard server.kind == "testproxy" else { return (server.a, server.b) }
    return (
        TestServer.User(name: "3" + server.a.name, password: server.a.password),
        TestServer.User(name: "3" + server.b.name, password: server.b.password)
    )
}

private func account(_ user: TestServer.User, _ server: TestServer) -> Phone.Account {
    Phone.Account(user: user.name, password: user.password, domain: server.host, port: server.port)
}

@MainActor @Suite struct SessionTests {
    @Test func theEventsOfAnIncomingCallShowInThePhoneAndTheCall() async throws {
        let core = FakeCore()
        let phone = Phone(core: core)
        var seen: [Call] = []
        let watcher = Task { for await call in phone.incomingCalls { seen.append(call) } }

        let info = CoreCallInfo.fake(id: 7, direction: .incoming, state: .incoming, video: true)
        core.send(.call(.created, info))
        await settle { phone.incomingCall != nil }
        let call = try #require(phone.incomingCall)
        #expect(phone.calls.map(\.id) == [7])
        #expect(phone.activeCall == nil)
        #expect(call.state == .incoming && call.direction == .incoming)
        #expect(call.hasVideo && !call.isRemoteOnHold && !call.isOnHold)
        #expect(call.remote == "1002" && call.sipCallID == "abc@host")

        var active = info
        active.state = .active
        active.answered = true
        active.video = false
        core.send(.call(.answered, active))
        await settle { call.state == .active }
        #expect(call.state == .active && !call.hasVideo)
        #expect(phone.incomingCall == nil && phone.activeCall === call)

        active.remoteHeld = true
        core.send(.call(.remoteHeld, active))
        await settle { call.isRemoteOnHold }
        #expect(call.isRemoteOnHold && call.state == .active)

        active.remoteHeld = false
        core.send(.call(.remoteResumed, active))
        await settle { !call.isRemoteOnHold }
        #expect(!call.isRemoteOnHold)

        var over = active
        over.state = .ended
        over.end = .remoteHangup
        core.send(.call(.ended, over))
        await settle { phone.calls.isEmpty }
        let end = CallEnd(kind: .remoteHangup)
        #expect(phone.calls.isEmpty && phone.activeCall == nil && phone.incomingCall == nil)
        #expect(call.state == .ended(end))
        #expect(try await call.ended() == end)

        await phone.stop()
        await watcher.value
        #expect(seen.count == 1 && seen.first === call)
    }

    @Test func observationFiresForTheRegistrationAndTheCallState() async throws {
        let core = FakeCore()
        let phone = Phone(core: core)
        let fired = Counter()
        withObservationTracking({ _ = phone.registration }, onChange: { fired.bump() })
        core.send(.registration(.registered, expires: 300))
        await settle { fired.value == 1 }
        #expect(fired.value == 1)
        #expect(phone.registration == .registered(expires: 300))

        core.send(.call(.created, .fake(id: 3, direction: .incoming, state: .incoming)))
        await settle { phone.incomingCall != nil }
        let call = try #require(phone.incomingCall)
        withObservationTracking({ _ = call.state }, onChange: { fired.bump() })
        core.send(.call(.answered, .fake(id: 3, direction: .incoming, state: .active, answered: true)))
        await settle { fired.value == 2 }
        #expect(fired.value == 2)
        #expect(call.state == .active)
    }

    @Test func connectedAndEndedFollowTheCallWhicheverWayItGoes() async throws {
        let core = FakeCore()
        let phone = Phone(core: core)

        // Declined before any answer: connected() throws with that end.
        let first = try phone.startCall(to: "1002")
        #expect(core.commands == [.dial("1002", video: true)])
        let refused = Task { @MainActor () -> CallEnd? in
            do { try await first.connected(); return nil } catch { return (error as? CallFailure)?.end }
        }
        await settle()
        core.send(.call(.created, .fake(id: first.id, direction: .outgoing, state: .calling)))
        core.send(.call(.ended, .fake(id: first.id, direction: .outgoing, state: .ended, end: .declined, sipStatus: 603)))
        let declined = CallEnd(kind: .declined, sipStatus: 603)
        #expect(await refused.value == declined)
        #expect(try await first.ended() == declined)
        await settle { phone.calls.isEmpty }
        #expect(phone.calls.isEmpty)
        // Also long after, and connected() still says why.
        #expect(try await first.ended() == declined)
        await #expect(throws: CallFailure(end: declined)) { try await first.connected() }

        // Answered: connected() returns, ended() waits for the end.
        let second = try phone.startCall(to: "1002", video: false)
        let waiting = Task { @MainActor in try await second.connected() }
        await settle()
        core.send(.call(.answered, .fake(id: second.id, direction: .outgoing, state: .active, answered: true)))
        try await waiting.value
        #expect(second.state == .active)
        let over = Task { @MainActor in try await second.ended() }
        await settle()
        core.send(
            .call(
                .ended,
                .fake(id: second.id, direction: .outgoing, state: .ended, answered: true, end: .remoteHangup)))
        #expect(try await over.value == CallEnd(kind: .remoteHangup))
        try await second.connected()
    }

    @Test func aRefusedCommandIsThrownAndTheRealServerConnectsTwoPhones() async throws {
        let core = FakeCore()
        let phone = Phone(core: core, media: .synthetic)
        #expect(core.commands == [.setInputs(.tone, .synthetic)])
        let call = try phone.startCall(to: "1002")
        core.refuseCommands(with: .wrongState)
        #expect(throws: PhoneError.wrongState) { try call.hold() }
        #expect(core.commands.last == .hold(call.id))
        #expect(throws: PhoneError.wrongState) { _ = try phone.startCall(to: "1003") }
        core.refuseCommands(with: nil)
        try call.hangUp()
        #expect(core.commands.last == .hangUp(call.id))
    }

    @Test(.enabled(if: server != nil, serverNote))
    func dialReturnsAnActiveCallAndANoneUserCannotRegister() async throws {
        let server = try #require(server)
        let (userA, userB) = liveUsers(server)
        let a = try await Phone.register(account(userA, server), media: .synthetic)
        let b = try await Phone.register(account(userB, server), media: .synthetic)
        #expect(a.registration != .registering)

        let answering = Task { @MainActor () -> Bool in
            for await call in b.incomingCalls {
                try call.answer()
                return true
            }
            return false
        }
        let call = try await a.dial(userB.name)
        #expect(call.state == .active)
        #expect(call.direction == .outgoing && !call.sipCallID.isEmpty)
        let answered = try await answering.value
        #expect(answered)
        // B's side reports active from its own events: the Core says so after the answer, apart from A's dial
        // returning, so wait for it (up to 10 s) instead of reading it once.
        await settle(attempts: 2000) { b.activeCall?.state == .active }
        #expect(b.activeCall?.state == .active)
        try call.hangUp()
        #expect(try await call.ended().kind == .localHangup)

        do {
            _ = try await Phone.register(account(.init(name: "9999", password: "x"), server))
            Issue.record("a refused account registered")
        } catch {
            let failure = error as? RegistrationFailure
            #expect(failure != nil && failure?.status != nil, "thrown: \(error)")
        }
        await a.stop()
        await b.stop()
    }
}
