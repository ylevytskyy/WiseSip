import AVFoundation
import Foundation
import Testing

@testable import WiseSip

/// A Bridge whose mode changes a test sends by hand and whose commands are recorded.
final class FakeBridge: BridgeBridging, @unchecked Sendable {
    enum Command: Equatable {
        case focus(UInt, call: UInt64), hold(UInt, call: UInt64), split(UInt, call: UInt64), merge([UInt], calls: [UInt64])
    }

    private let lock = NSLock()
    private var log: [Command] = []
    private var refusal: PhoneError?
    private var modeHandler: BridgeModeHandler?
    private var audioHandler: BridgeAudioHandler?
    private var stops = 0
    private var watched: [FakeCore] = []
    private var phonesWereStopped: Bool?
    private var stopRefusal: PhoneError?
    private var stopDelay: Duration = .zero

    /// The phones that must have stopped when the Bridge does.
    func watch(_ cores: [FakeCore]) { lock.withLock { watched = cores } }
    var commands: [Command] { lock.withLock { log } }
    var stopCount: Int { lock.withLock { stops } }
    /// At the Bridge's stop: had every watched phone stopped? nil before the stop.
    var phonesStoppedFirst: Bool? { lock.withLock { phonesWereStopped } }
    func refuse(with error: PhoneError?) { lock.withLock { refusal = error } }
    /// The Bridge's stop answers `error` (nil: it stops) after `delay`.
    func refuseStop(with error: PhoneError?, after delay: Duration = .zero) {
        lock.withLock {
            stopRefusal = error
            stopDelay = delay
        }
    }

    var onAudio: BridgeAudioHandler? {
        get { lock.withLock { audioHandler } }
        set { lock.withLock { audioHandler = newValue } }
    }

    var onMode: BridgeModeHandler? {
        get { lock.withLock { modeHandler } }
        set { lock.withLock { modeHandler = newValue } }
    }

    func send(mode: LegMode, for phone: UInt) { onMode?(phone, mode) }

    private func record(_ command: Command) throws(PhoneError) {
        let error: PhoneError? = lock.withLock {
            log.append(command)
            return refusal
        }
        if let error { throw error }
    }

    func pushAudio(_ buffer: AVAudioPCMBuffer) throws(PhoneError) {}
    func focus(_ phone: any CoreBridging, call: UInt64) throws(PhoneError) { try record(.focus(phone.phoneKey, call: call)) }
    func hold(_ phone: any CoreBridging, call: UInt64) throws(PhoneError) { try record(.hold(phone.phoneKey, call: call)) }
    func split(_ phone: any CoreBridging, call: UInt64) throws(PhoneError) { try record(.split(phone.phoneKey, call: call)) }
    func merge(_ phones: [any CoreBridging], calls: [UInt64]) throws(PhoneError) {
        try record(.merge(phones.map(\.phoneKey), calls: calls))
    }

    func stop() async throws(PhoneError) {
        let (error, delay): (PhoneError?, Duration) = lock.withLock {
            stops += 1
            phonesWereStopped = watched.allSatisfy { $0.commands.contains(.stop) }
            return (stopRefusal, stopDelay)
        }
        if delay > .zero { try? await Task.sleep(for: delay) }
        if let error { throw error }
    }
}

@MainActor private final class EventLog {
    private(set) var events: [Accounts.Event] = []
    /// The stream ended.
    private(set) var finished = false
    private var task: Task<Void, Never>?

    init(_ accounts: Accounts) {
        let stream = accounts.events
        task = Task { [weak self] in
            for await event in stream { self?.events.append(event) }
            self?.finished = true
        }
    }

    deinit { task?.cancel() }

    /// Waits (at most 5 s) until `count` events match; returns the matching ones.
    func wait(_ count: Int = 1, for match: (Accounts.Event) -> Bool) async -> [Accounts.Event] {
        for _ in 0..<500 {
            let found = events.filter(match)
            if found.count >= count { return found }
            try? await Task.sleep(for: .milliseconds(10))
        }
        return events.filter(match)
    }
}

@MainActor private struct Rig {
    let accounts: Accounts
    let bridge = FakeBridge()
    let coreA = FakeCore(phoneKey: 101)
    let coreB = FakeCore(phoneKey: 102)
    let a = Phone.Account(user: "1111", password: "x", domain: "pbx.test")
    let b = Phone.Account(user: "1112", password: "x", domain: "pbx.test")
    let phoneA: Phone
    let phoneB: Phone

    init() throws {
        let cores = ["1111": coreA, "1112": coreB]
        accounts = Accounts(bridge: bridge, media: .custom) { account throws(PhoneError) in
            guard let core = cores[account.user] else { throw .invalidArgument }
            return core
        }
        phoneA = try accounts.add(a)
        phoneB = try accounts.add(b)
        bridge.watch([coreA, coreB])
    }
}

private func ringing(_ id: UInt64, state: CoreCallState = .active) -> CoreEvent {
    .call(.created, .fake(id: id, direction: .incoming, state: state))
}

@MainActor @Suite(.serialized) struct AccountsTests {
    @Test func eventsAreTaggedWithTheirOwnAccountAndTwoCallsWithTheSameIdAreDistinct() async throws {
        let rig = try Rig()
        let log = EventLog(rig.accounts)
        rig.coreA.send(.registration(.registered, expires: 300))
        rig.coreB.send(.registration(.failed, status: 403, reason: "Forbidden"))
        rig.coreA.send(ringing(1, state: .incoming))
        rig.coreB.send(ringing(1, state: .incoming))

        let registrations = await log.wait(2) { if case .registration = $0.kind { true } else { false } }
        let incoming = await log.wait(2) { if case .incoming = $0.kind { true } else { false } }
        let calls = log.events.filter { if case .call = $0.kind { true } else { false } }

        // Each phone reads its own stream, so the order between accounts is not fixed.
        func event(_ events: [Accounts.Event], _ user: String) -> Accounts.Event { events.first { $0.account.user == user }! }
        #expect(Set(registrations.map(\.account.user)) == ["1111", "1112"])
        guard case .registration(.registered(let expires)) = event(registrations, "1111").kind,
            case .registration(.failed(let status, _)) = event(registrations, "1112").kind
        else {
            Issue.record("expected A registered and B failed")
            return
        }
        #expect(expires == 300)
        #expect(status == 403)

        #expect(Set(incoming.map(\.account.user)) == ["1111", "1112"])
        // A ringing call's first state is its `.incoming`: no `.call` event follows for it.
        try await Task.sleep(for: .milliseconds(50))
        #expect(calls.isEmpty)
        #expect(log.events.filter { if case .call = $0.kind { true } else { false } }.isEmpty)
        guard case .incoming(let callA) = event(incoming, "1111").kind,
            case .incoming(let callB) = event(incoming, "1112").kind
        else {
            Issue.record("two incoming events expected")
            return
        }
        #expect(callA.id == 1 && callB.id == 1)
        #expect(callA !== callB)
        #expect(callA.account == rig.a)
        #expect(callB.account == rig.b)
        #expect(rig.phoneA.account == rig.a)
        #expect(rig.accounts.list == [rig.a, rig.b])
    }

    @Test func modesFromTheBridgeUpdateTheCallAndGiveModeEvents() async throws {
        let rig = try Rig()
        let log = EventLog(rig.accounts)
        rig.coreA.send(ringing(1))
        rig.coreB.send(ringing(1))
        let seen = await log.wait(2) { if case .incoming = $0.kind { true } else { false } }
        #expect(seen.count == 2)
        let callA = try #require(rig.phoneA.calls.first)
        let callB = try #require(rig.phoneB.calls.first)
        #expect(callA.mode == .idle)

        rig.bridge.send(mode: .held, for: 101)
        rig.bridge.send(mode: .merged, for: 102)
        let modes = await log.wait(2) { if case .mode = $0.kind { true } else { false } }
        #expect(callA.mode == .held)
        #expect(callB.mode == .merged)
        #expect(Set(modes.map(\.account.user)) == ["1111", "1112"])
        guard case .mode(let c0, let m0) = modes.first(where: { $0.account.user == "1111" })!.kind,
            case .mode(let c1, let m1) = modes.first(where: { $0.account.user == "1112" })!.kind
        else {
            Issue.record("two mode events expected")
            return
        }
        #expect(c0 === callA && m0 == .held)
        #expect(c1 === callB && m1 == .merged)

        // The call ends: its mode goes back to idle.
        rig.coreA.send(.call(.ended, .fake(id: 1, direction: .incoming, state: .ended, end: .remoteHangup)))
        let idle = await log.wait(1) { if case .mode(_, .idle) = $0.kind { true } else { false } }
        #expect(idle.first?.account == rig.a)
        #expect(callA.mode == .idle)
    }

    @Test func mergeReachesTheBridgeWithBothLegsAndRefusalsAreThrownUnchanged() async throws {
        let rig = try Rig()
        rig.coreA.send(ringing(1))
        rig.coreB.send(ringing(1))
        for _ in 0..<500 where rig.phoneA.calls.isEmpty || rig.phoneB.calls.isEmpty {
            try await Task.sleep(for: .milliseconds(10))
        }
        let callA = try #require(rig.phoneA.calls.first)
        let callB = try #require(rig.phoneB.calls.first)

        try rig.accounts.merge([callA, callB])
        try rig.accounts.split(callA)
        try rig.accounts.focus(callB)
        try rig.accounts.hold(callB)
        // Every routing command names the call as well as the phone.
        #expect(
            rig.bridge.commands == [
                .merge([101, 102], calls: [1, 1]), .split(101, call: 1), .focus(102, call: 1), .hold(102, call: 1),
            ])

        for error in [PhoneError.merged, .notMerged, .wrongState] {
            rig.bridge.refuse(with: error)
            #expect(throws: error) { try rig.accounts.merge([callA, callB]) }
            #expect(throws: error) { try rig.accounts.split(callA) }
            #expect(throws: error) { try rig.accounts.focus(callA) }
            #expect(throws: error) { try rig.accounts.hold(callA) }  // no answer is assumed, wrong_state included
        }
    }

    @Test func unknownAccountsAndForeignCallsAreInvalidAndDuplicatesAreRefused() async throws {
        let rig = try Rig()
        let stranger = Phone.Account(user: "9999", password: "x", domain: "pbx.test")
        #expect(throws: PhoneError.invalidArgument) { try rig.accounts.startCall(from: stranger, to: "1002") }
        await #expect(throws: PhoneError.invalidArgument) { try await rig.accounts.dial(from: stranger, to: "1002") }
        #expect(throws: PhoneError.invalidArgument) { try rig.accounts.add(rig.a) }

        let foreign = Call(id: 1, direction: .outgoing, remote: "1", state: .active, hasVideo: false, core: FakeCore())
        #expect(throws: PhoneError.invalidArgument) { try rig.accounts.merge([foreign, foreign]) }
        #expect(rig.bridge.commands.isEmpty)

        let call = try rig.accounts.startCall(from: rig.b, to: "1002", video: false)
        #expect(rig.coreB.commands == [.dial("1002", video: false)])
        #expect(rig.coreA.commands.isEmpty)
        #expect(call.account == rig.b)
    }

    @Test func removeStopsThatPhoneOnlyAndStopStopsPhonesBeforeTheBridge() async throws {
        let rig = try Rig()
        let log = EventLog(rig.accounts)
        await rig.accounts.remove(rig.a)
        #expect(rig.coreA.commands == [.stop])
        #expect(rig.coreB.commands.isEmpty)
        #expect(rig.accounts.list == [rig.b])
        #expect(rig.bridge.stopCount == 0)

        await rig.accounts.stop()
        #expect(rig.coreB.commands == [.stop])
        #expect(rig.bridge.stopCount == 1)
        #expect(rig.bridge.phonesStoppedFirst == true)
        #expect(throws: PhoneError.stopped) { try rig.accounts.add(rig.a) }
        await rig.accounts.stop()
        #expect(rig.bridge.stopCount == 1)
        _ = log
    }

    // MARK: Review fixes

    @Test func aRingingCallGivesOneIncomingThenOneCallEventForEachLaterChange() async throws {
        let rig = try Rig()
        let log = EventLog(rig.accounts)
        rig.coreA.send(ringing(1, state: .incoming))
        rig.coreA.send(.call(.answered, .fake(id: 1, direction: .incoming, state: .active, answered: true)))
        rig.coreA.send(.call(.ended, .fake(id: 1, direction: .incoming, state: .ended, end: .localHangup)))
        let all = await log.wait(3) { if case .mode = $0.kind { false } else { true } }
        func name(_ event: Accounts.Event) -> String {
            switch event.kind {
            case .incoming: "incoming"
            case .call: "call"
            case .registration: "registration"
            case .mode: "mode"
            case .message: "message"
            }
        }
        let names = all.map(name)
        #expect(names.count == 3, "\(names)")
        #expect(names.first == "incoming")
        #expect(names == ["incoming", "call", "call"])
    }

    @Test func afterStopBeginsEveryCommandFailsWithStopped() async throws {
        let rig = try Rig()
        let call = try rig.accounts.startCall(from: rig.a, to: "1002")
        let stopping = Task { @MainActor in await rig.accounts.stop() }
        await Task.yield()
        #expect(throws: PhoneError.stopped) { try rig.accounts.add(Phone.Account(user: "9", password: "x", domain: "pbx.test")) }
        #expect(throws: PhoneError.stopped) { try rig.accounts.startCall(from: rig.a, to: "1002") }
        await #expect(throws: PhoneError.stopped) { try await rig.accounts.dial(from: rig.a, to: "1002") }
        #expect(throws: PhoneError.stopped) { try rig.accounts.merge([call]) }
        #expect(throws: PhoneError.stopped) { try rig.accounts.split(call) }
        #expect(throws: PhoneError.stopped) { try rig.accounts.focus(call) }
        #expect(throws: PhoneError.stopped) { try rig.accounts.hold(call) }
        let format = try #require(AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 48000, channels: 1, interleaved: true))
        let buffer = try #require(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 10))
        buffer.frameLength = 10
        #expect(rig.accounts.pushAudio(buffer) == .stopped)
        await stopping.value
        #expect(rig.bridge.commands.isEmpty)
    }

    @Test func aSecondStopWaitsForTheFirstAndReturnsItsResult() async throws {
        let rig = try Rig()
        rig.bridge.refuseStop(with: .wrongState, after: .milliseconds(100))
        async let first = rig.accounts.stop()
        await Task.yield()
        async let second = rig.accounts.stop()
        let (a, b) = await (first, second)
        #expect(a == .wrongState)
        #expect(b == .wrongState)
        #expect(rig.bridge.stopCount == 1)
        #expect(rig.coreA.commands == [.stop] && rig.coreB.commands == [.stop])
    }

    @Test func aBridgeThatRefusesToStopIsReportedAndEveryPhoneWasStoppedFirst() async throws {
        let rig = try Rig()
        rig.bridge.refuseStop(with: .wrongState)
        let result = await rig.accounts.stop()
        #expect(result == .wrongState)
        #expect(rig.coreA.commands == [.stop])
        #expect(rig.coreB.commands == [.stop])
        #expect(rig.bridge.phonesStoppedFirst == true)
        // The Core may still call back: the handlers stay until a stop succeeds.
        #expect(rig.bridge.onMode != nil)
        #expect(rig.bridge.onAudio != nil)

        // A later stop tries the Bridge again and does not stop the phones twice.
        rig.bridge.refuseStop(with: nil)
        #expect(await rig.accounts.stop() == nil)
        #expect(rig.bridge.stopCount == 2)
        #expect(rig.coreA.commands == [.stop])
        #expect(await rig.accounts.stop() == nil)
        #expect(rig.bridge.stopCount == 2)
    }

    @Test func aLegModeBelongsToThePhonesActiveCallOnlyAndEveryOtherCallIsIdle() async throws {
        let rig = try Rig()
        let log = EventLog(rig.accounts)
        rig.coreA.send(ringing(1))
        rig.coreA.send(ringing(2, state: .incoming))
        _ = await log.wait(2) { if case .incoming = $0.kind { true } else { false } }
        let first = try #require(rig.phoneA.calls.first { $0.id == 1 })
        let second = try #require(rig.phoneA.calls.first { $0.id == 2 })

        rig.bridge.send(mode: .private, for: 101)
        _ = await log.wait(1) { if case .mode(_, .private) = $0.kind { true } else { false } }
        #expect(first.mode == .private)
        #expect(second.mode == .idle)

        // The first call ends and the second is answered: the old mode is gone, the Bridge's next one applies to it.
        rig.coreA.send(.call(.ended, .fake(id: 1, direction: .incoming, state: .ended, end: .remoteHangup)))
        rig.coreA.send(.call(.answered, .fake(id: 2, direction: .incoming, state: .active, answered: true)))
        for _ in 0..<500 where second.state != .active { try await Task.sleep(for: .milliseconds(10)) }
        #expect(second.state == .active)
        #expect(second.mode == .idle)
        rig.bridge.send(mode: .merged, for: 101)
        _ = await log.wait(1) { if case .mode(_, .merged) = $0.kind { true } else { false } }
        #expect(second.mode == .merged)
        #expect(first.mode == .idle)
    }

    @Test func aModeThatComesBeforeTheCallIsKeptAndAppliedWhenTheCallBecomesActive() async throws {
        let rig = try Rig()
        let log = EventLog(rig.accounts)
        rig.bridge.send(mode: .merged, for: 101)
        try await Task.sleep(for: .milliseconds(50))
        rig.coreA.send(ringing(1, state: .incoming))
        _ = await log.wait(1) { if case .incoming = $0.kind { true } else { false } }
        let call = try #require(rig.phoneA.calls.first)
        #expect(call.mode == .idle)
        rig.coreA.send(.call(.answered, .fake(id: 1, direction: .incoming, state: .active, answered: true)))
        _ = await log.wait(1) { if case .mode(_, .merged) = $0.kind { true } else { false } }
        #expect(call.mode == .merged)
    }

    @Test func aModeEndsWithItsCallAndDoesNotReachTheNextOne() async throws {
        let rig = try Rig()
        let log = EventLog(rig.accounts)
        rig.coreA.send(ringing(1))
        _ = await log.wait(1) { if case .incoming = $0.kind { true } else { false } }
        rig.bridge.send(mode: .private, for: 101)
        _ = await log.wait(1) { if case .mode(_, .private) = $0.kind { true } else { false } }
        rig.coreA.send(.call(.ended, .fake(id: 1, direction: .incoming, state: .ended, end: .remoteHangup)))
        _ = await log.wait(1) { if case .mode(_, .idle) = $0.kind { true } else { false } }

        rig.coreA.send(ringing(2))
        _ = await log.wait(2) { if case .incoming = $0.kind { true } else { false } }
        let next = try #require(rig.phoneA.calls.first { $0.id == 2 })
        #expect(next.state == .active)
        #expect(next.mode == .idle)
    }

    /// R7: when a call ends its mode is idle before the ended state can be seen, the ended event is its last
    /// event, and no mode event names it afterwards. The Core gives the end and the leg's idle on different
    /// threads, so both orders are played.
    private func playEnd(endFirst: Bool) async throws {
        let rig = try Rig()
        let log = EventLog(rig.accounts)
        rig.coreA.send(ringing(1))
        _ = await log.wait(1) { if case .incoming = $0.kind { true } else { false } }
        rig.bridge.send(mode: .private, for: 101)
        _ = await log.wait(1) { if case .mode(_, .private) = $0.kind { true } else { false } }
        let call = try #require(rig.phoneA.calls.first)

        var modeWhenEndedWasStored: Accounts.Mode?
        let accountsUpdate = rig.phoneA.onUpdate
        rig.phoneA.onUpdate = { update in
            if case .call(let changed) = update, case .ended = changed.state { modeWhenEndedWasStored = changed.mode }
            accountsUpdate?(update)
        }
        let end = CoreEvent.call(.ended, .fake(id: 1, direction: .incoming, state: .ended, end: .remoteHangup))
        if endFirst {
            rig.coreA.send(end)
            _ = await log.wait(1) { if case .call(let c) = $0.kind, case .ended = c.state { true } else { false } }
            rig.bridge.send(mode: .idle, for: 101)
        } else {
            rig.bridge.send(mode: .idle, for: 101)
            _ = await log.wait(1) { if case .mode(_, .idle) = $0.kind { true } else { false } }
            rig.coreA.send(end)
        }
        _ = await log.wait(1) { if case .call(let c) = $0.kind, case .ended = c.state { true } else { false } }
        try await Task.sleep(for: .milliseconds(150))  // a mode event that comes late would be here by now

        let names: [String] = log.events.compactMap { event in
            switch event.kind {
            case .call(let changed) where changed === call:
                if case .ended = changed.state { return "ended" }
                return "call"
            case .mode(let changed, let mode) where changed === call: return "mode \(mode)"
            default: return nil
            }
        }
        #expect(names.last == "ended", "events of the call: \(names)")
        // R13: one idle mode event, naming this call, before its ended event, whichever the Core gave first.
        #expect(names.filter { $0 == "mode idle" }.count == 1, "events of the call: \(names)")
        if let idle = names.firstIndex(of: "mode idle"), let ended = names.firstIndex(of: "ended") {
            #expect(idle < ended, "events of the call: \(names)")
        }
        #expect(names.filter { $0 == "ended" }.count == 1, "events of the call: \(names)")
        #expect(modeWhenEndedWasStored == .idle, "the mode when the ended state was stored: \(String(describing: modeWhenEndedWasStored))")
        #expect(call.mode == .idle)
    }

    @Test func whenACallEndsItsModeIsIdleBeforeTheEndedStateAndNothingFollowsItEndFirst() async throws {
        try await playEnd(endFirst: true)
    }

    @Test func whenACallEndsItsModeIsIdleBeforeTheEndedStateAndNothingFollowsItIdleFirst() async throws {
        try await playEnd(endFirst: false)
    }

    @Test func aRemovedPhoneIsOutOfTheListAtOnceSoNoCommandReachesIt() async throws {
        let rig = try Rig()
        let log = EventLog(rig.accounts)
        rig.coreA.send(ringing(1))
        _ = await log.wait(1) { if case .incoming = $0.kind { true } else { false } }
        let call = try #require(rig.phoneA.calls.first)
        rig.bridge.send(mode: .private, for: 101)
        _ = await log.wait(1) { if case .mode(_, .private) = $0.kind { true } else { false } }

        // While the phone stops, no routing command can reach it.
        let removing = Task { @MainActor in await rig.accounts.remove(rig.a) }
        await Task.yield()
        #expect(throws: PhoneError.noSuchCall) { try rig.accounts.hold(call) }
        #expect(throws: PhoneError.noSuchCall) { try rig.accounts.merge([call]) }
        await removing.value
        #expect(rig.bridge.commands.isEmpty)

        #expect(rig.accounts.list == [rig.b])

    }

    @Test func aHandleThatComesBackAfterRemoveStartsWithoutTheOldMode() async throws {
        final class Cores { var queue: [FakeCore] = [FakeCore(phoneKey: 101), FakeCore(phoneKey: 101)] }
        let cores = Cores()
        let bridge = FakeBridge()
        let accounts = Accounts(bridge: bridge, media: .custom) { _ throws(PhoneError) in cores.queue.removeFirst() }
        let log = EventLog(accounts)
        let account = Phone.Account(user: "1111", password: "x", domain: "pbx.test")
        let old = cores.queue[0]
        let new = cores.queue[1]
        try accounts.add(account)
        old.send(ringing(1))
        _ = await log.wait(1) { if case .incoming = $0.kind { true } else { false } }
        bridge.send(mode: .private, for: 101)
        _ = await log.wait(1) { if case .mode(_, .private) = $0.kind { true } else { false } }

        await accounts.remove(account)
        let phone = try accounts.add(account)
        new.send(ringing(2))
        _ = await log.wait(2) { if case .incoming = $0.kind { true } else { false } }
        let call = try #require(phone.calls.first)
        #expect(call.state == .active)
        #expect(call.mode == .idle)
    }

    // MARK: M13.4: R9 to R13

    /// A phone that does not finish stopping for a while: the stop is "being done" for 300 ms.
    private final class SlowStopCore: CoreBridging, @unchecked Sendable {
        let inner: FakeCore
        init(phoneKey: UInt) { inner = FakeCore(phoneKey: phoneKey) }
        var events: AsyncStream<CoreEvent> { inner.events }
        var inputs: AsyncStream<CoreInput> { inner.inputs }
        var modeSink: @Sendable (LegMode) -> Void { inner.modeSink }
        var phoneKey: UInt { inner.phoneKey }
        var onAudio: CoreAudioHandler? {
            get { inner.onAudio }
            set { inner.onAudio = newValue }
        }
        var onVideo: CoreVideoHandler? {
            get { inner.onVideo }
            set { inner.onVideo = newValue }
        }
        func dial(_ target: String, video: Bool) throws(PhoneError) -> UInt64 { try inner.dial(target, video: video) }
        func answer(call: UInt64, video: Bool) throws(PhoneError) { try inner.answer(call: call, video: video) }
        func decline(call: UInt64) throws(PhoneError) { try inner.decline(call: call) }
        func hangUp(call: UInt64) throws(PhoneError) { try inner.hangUp(call: call) }
        func hold(call: UInt64) throws(PhoneError) { try inner.hold(call: call) }
        func resume(call: UInt64) throws(PhoneError) { try inner.resume(call: call) }
        func sendDTMF(call: UInt64, digits: String) throws(PhoneError) { try inner.sendDTMF(call: call, digits: digits) }
        func setMuted(_ muted: Bool) throws(PhoneError) {}
        func setCameraEnabled(_ enabled: Bool) throws(PhoneError) {}
        func setInputs(audio: CoreAudioInput, video: CoreVideoInput) {}
        func stats(call: UInt64) async -> CallStats? { nil }
        func stop() async {
            try? await Task.sleep(for: .milliseconds(300))
            await inner.stop()
        }
    }

    private func until(_ condition: @MainActor () -> Bool) async {
        for _ in 0..<500 where !condition() { try? await Task.sleep(for: .milliseconds(10)) }
    }

    private func isEnded(_ call: Call) -> Bool {
        if case .ended = call.state { true } else { false }
    }

    /// R9: a routing command names a call; one that has ended is no call, however the phone goes on.
    @Test func aCommandOnACallThatEndedIsRefusedWithNoSuchCallAndNothingChangesEvenWhenANewCallRunsOnThePhone() async throws {
        let rig = try Rig()
        rig.coreA.send(ringing(1))
        rig.coreB.send(ringing(1))
        await until { rig.phoneA.calls.count == 1 && rig.phoneB.calls.count == 1 }
        let old = try #require(rig.phoneA.calls.first)
        let other = try #require(rig.phoneB.calls.first)
        rig.coreA.send(.call(.ended, .fake(id: 1, direction: .incoming, state: .ended, end: .remoteHangup)))
        await until { isEnded(old) }
        rig.coreA.send(ringing(2))
        await until { rig.phoneA.calls.first?.id == 2 }
        let new = try #require(rig.phoneA.calls.first)

        #expect(throws: PhoneError.noSuchCall) { try rig.accounts.hold(old) }
        #expect(throws: PhoneError.noSuchCall) { try rig.accounts.focus(old) }
        #expect(throws: PhoneError.noSuchCall) { try rig.accounts.split(old) }
        #expect(throws: PhoneError.noSuchCall) { try rig.accounts.merge([old]) }
        #expect(rig.bridge.commands.isEmpty, "it acted on the new call: \(rig.bridge.commands)")

        // merge checks every call before it changes any.
        #expect(throws: PhoneError.noSuchCall) { try rig.accounts.merge([other, old]) }
        #expect(throws: PhoneError.noSuchCall) { try rig.accounts.merge([old, other]) }
        #expect(rig.bridge.commands.isEmpty, "a merge went to the Bridge with an ended call: \(rig.bridge.commands)")

        try rig.accounts.merge([new, other])
        #expect(rig.bridge.commands == [.merge([101, 102], calls: [new.id, other.id])])
    }

    @Test func aCommandOnACallOfAPhoneThatWasRemovedAndAddedAgainIsRefusedWithNoSuchCall() async throws {
        let rig = try Rig()
        rig.coreA.send(ringing(1))
        await until { rig.phoneA.calls.count == 1 }
        let old = try #require(rig.phoneA.calls.first)
        await rig.accounts.remove(rig.a)
        let again = try rig.accounts.add(rig.a)
        #expect(again !== rig.phoneA)

        #expect(throws: PhoneError.noSuchCall) { try rig.accounts.hold(old) }
        #expect(throws: PhoneError.noSuchCall) { try rig.accounts.focus(old) }
        #expect(throws: PhoneError.noSuchCall) { try rig.accounts.split(old) }
        #expect(throws: PhoneError.noSuchCall) { try rig.accounts.merge([old]) }
        #expect(rig.bridge.commands.isEmpty)
    }

    @Test func aCommandNamesThePhonesCurrentCallAndNoOtherOfThatPhone() async throws {
        let rig = try Rig()
        rig.coreA.send(ringing(1))
        rig.coreA.send(ringing(2))
        await until { rig.phoneA.calls.count == 2 }
        let first = try #require(rig.phoneA.calls.first { $0.id == 1 })
        let second = try #require(rig.phoneA.calls.first { $0.id == 2 })
        #expect(throws: PhoneError.noSuchCall) { try rig.accounts.hold(first) }
        #expect(rig.bridge.commands.isEmpty)
        try rig.accounts.hold(second)
        #expect(rig.bridge.commands == [.hold(101, call: 2)])
    }

    @Test func aCallThatIsNotActiveYetIsPassedOnSoTheCoreAnswersAndAnOlderCallOfThePhoneIsNoSuchCall() async throws {
        let rig = try Rig()
        let calling = try rig.accounts.startCall(from: rig.a, to: "1002")
        try rig.accounts.hold(calling)  // the Core answers wrong_state; the fake bridge records it
        #expect(rig.bridge.commands == [.hold(101, call: calling.id)])
        rig.coreA.send(ringing(7, state: .incoming))
        await until { rig.phoneA.calls.count == 2 }
        // The newest call that has not ended is the ringing one; the dialled one is no longer the current call.
        #expect(throws: PhoneError.noSuchCall) { try rig.accounts.hold(calling) }
        #expect(rig.bridge.commands.count == 1)
    }

    /// R10: an account is its user and domain, nothing else.
    @Test func anAccountIsItsUserAndDomainAndNeverItsPassword() async throws {
        let rig = try Rig()
        let samePerson = Phone.Account(user: "1111", password: "another", domain: "pbx.test", port: 5070)
        #expect(throws: PhoneError.invalidArgument) { try rig.accounts.add(samePerson) }
        #expect(rig.accounts.list == [rig.a, rig.b])

        _ = try rig.accounts.startCall(from: samePerson, to: "1002", video: false)
        let dialing = Task { @MainActor in try await rig.accounts.dial(from: samePerson, to: "1003") }
        await until { rig.coreA.commands.contains(.dial("1003", video: true)) }
        dialing.cancel()
        #expect(rig.coreA.commands.contains(.dial("1002", video: false)))
        #expect(rig.coreB.commands.isEmpty)

        await rig.accounts.remove(samePerson)
        #expect(rig.accounts.list == [rig.b])
        #expect(rig.coreA.commands.contains(.stop))
        #expect(rig.coreB.commands.isEmpty)
    }

    /// R11: after a good stop there is nothing left and the stream has ended, after what was decided.
    @Test func afterAGoodStopListAndPhonesAreEmptyAndTheEventStreamHasEndedAfterTheLastDecision() async throws {
        let rig = try Rig()
        let log = EventLog(rig.accounts)
        rig.coreA.send(ringing(1))
        await until { rig.phoneA.calls.count == 1 }
        rig.bridge.send(mode: .private, for: 101)  // decided just before the stop

        #expect(await rig.accounts.stop() == nil)
        #expect(rig.accounts.list.isEmpty)
        #expect(rig.accounts.phones.isEmpty)
        await until { log.finished }
        #expect(log.finished, "the event stream did not end")
        let sawMode = log.events.contains { if case .mode(_, .private) = $0.kind { true } else { false } }
        #expect(sawMode, "the mode decided before the stop was not delivered: \(log.events.count) events")
    }

    @Test func aRefusedBridgeStopKeepsTheEventStreamOpenAndALaterGoodStopEmptiesEverything() async throws {
        let rig = try Rig()
        let log = EventLog(rig.accounts)
        rig.bridge.refuseStop(with: .wrongState)
        #expect(await rig.accounts.stop() == .wrongState)
        try await Task.sleep(for: .milliseconds(150))
        #expect(!log.finished, "the stream ended although the Bridge did not stop")

        rig.bridge.refuseStop(with: nil)
        #expect(await rig.accounts.stop() == nil)
        #expect(rig.accounts.list.isEmpty)
        #expect(rig.accounts.phones.isEmpty)
        await until { log.finished }
        #expect(log.finished)
    }

    /// R12: a phone the app stopped itself.
    @Test func routingACallOfAPhoneTheAppStoppedItselfIsRefusedWithStoppedAndReachesNoBridge() async throws {
        let rig = try Rig()
        rig.coreA.send(ringing(1))
        rig.coreB.send(ringing(1))
        await until { rig.phoneA.calls.count == 1 && rig.phoneB.calls.count == 1 }
        let call = try #require(rig.phoneA.calls.first)
        let other = try #require(rig.phoneB.calls.first)
        await rig.phoneA.stop()

        #expect(throws: PhoneError.stopped) { try rig.accounts.hold(call) }
        #expect(throws: PhoneError.stopped) { try rig.accounts.focus(call) }
        #expect(throws: PhoneError.stopped) { try rig.accounts.split(call) }
        #expect(throws: PhoneError.stopped) { try rig.accounts.merge([other, call]) }
        #expect(rig.bridge.commands.isEmpty, "a command reached the Bridge: \(rig.bridge.commands)")
    }

    @Test func routingWhileTheAppStopsThePhoneIsRefusedWithStoppedAndReachesNoBridge() async throws {
        let core = SlowStopCore(phoneKey: 101)
        let bridge = FakeBridge()
        let accounts = Accounts(bridge: bridge, media: .custom) { _ throws(PhoneError) in core }
        let phone = try accounts.add(Phone.Account(user: "1111", password: "x", domain: "pbx.test"))
        core.inner.send(ringing(1))
        await until { phone.calls.count == 1 }
        let call = try #require(phone.calls.first)

        let stopping = Task { @MainActor in await phone.stop() }
        await Task.yield()
        #expect(throws: PhoneError.stopped) { try accounts.focus(call) }
        #expect(throws: PhoneError.stopped) { try accounts.hold(call) }
        await stopping.value
        #expect(throws: PhoneError.stopped) { try accounts.split(call) }
        #expect(bridge.commands.isEmpty, "a command reached the Bridge: \(bridge.commands)")
    }

    /// R3 follows R9: the leg's mode belongs to the phone's newest active call.
    @Test func aLegModeBelongsToThePhonesNewestActiveCall() async throws {
        let rig = try Rig()
        let log = EventLog(rig.accounts)
        rig.coreA.send(ringing(1))
        rig.coreA.send(ringing(2))
        await until { rig.phoneA.calls.count == 2 }
        let first = try #require(rig.phoneA.calls.first { $0.id == 1 })
        let second = try #require(rig.phoneA.calls.first { $0.id == 2 })
        rig.bridge.send(mode: .private, for: 101)
        _ = await log.wait(1) { if case .mode(_, .private) = $0.kind { true } else { false } }
        #expect(second.mode == .private)
        #expect(first.mode == .idle)
    }

    // MARK: One ordered queue for a phone's events and modes

    /// The M13.2 order: a phone's mode comes after its earlier events. `ahead` events are queued before the end of
    /// call 1, `busy`: the main actor is held for 20 ms while the Core's thread delivers. Returns how many rounds
    /// left call 2 without its private mode.
    private func roundsWithoutPrivate(_ rounds: Int, busy: Bool, ahead: Int) async throws -> Int {
        var lost = 0
        for _ in 0..<rounds {
            let rig = try Rig()
            rig.coreA.send(ringing(1, state: .incoming))
            rig.coreA.send(.call(.answered, .fake(id: 1, direction: .incoming, state: .active, answered: true)))
            rig.bridge.send(mode: .private, for: 101)
            let first = try #require(await waitFor { rig.phoneA.calls.first { $0.id == 1 && $0.mode == .private } })
            _ = first
            let core = rig.coreA, bridge = rig.bridge
            let feed = Thread {
                for _ in 0..<ahead { core.send(.call(.remoteHeld, .fake(id: 1, direction: .incoming, state: .active, answered: true))) }
                core.send(.call(.ended, .fake(id: 1, direction: .incoming, state: .ended, end: .remoteHangup)))
                bridge.send(mode: .idle, for: 101)
                core.send(ringing(2, state: .incoming))
                core.send(.call(.answered, .fake(id: 2, direction: .incoming, state: .active, answered: true)))
                bridge.send(mode: .private, for: 101)
            }
            feed.start()
            if busy { usleep(20_000) }
            let next = await waitFor { rig.phoneA.calls.first { $0.id == 2 && $0.mode == .private } }
            if next == nil { lost += 1 }
        }
        return lost
    }

    /// Waits (at most 150 ms) until `find` returns something.
    private func waitFor<T>(_ find: @MainActor () -> T?) async -> T? {
        for _ in 0..<30 {
            if let found = find() { return found }
            try? await Task.sleep(for: .milliseconds(5))
        }
        return find()
    }

    @Test func aNewCallsPrivateIsNeverLostToTheEndOfTheCallBeforeIt() async throws {
        for ahead in [0, 2, 4, 10] {
            let lostBusy = try await roundsWithoutPrivate(40, busy: true, ahead: ahead)
            #expect(lostBusy == 0, "main actor busy, \(ahead) events ahead: \(lostBusy) of 40 left without the private mode")
        }
        let lostFree = try await roundsWithoutPrivate(40, busy: false, ahead: 4)
        #expect(lostFree == 0, "main actor free, 4 events ahead: \(lostFree) of 40")
    }

    @Test func twoHundredRoundsOfTheEndThenTheNextCallsPrivateAreInOrder() async throws {
        let lost = try await roundsWithoutPrivate(200, busy: true, ahead: 4)
        #expect(lost == 0, "\(lost) of 200 rounds left call 2 without its private mode")
    }

    /// A merge gives each phone's leg its own mode; each phone's events and modes are in order, and the app sees the
    /// two phones' mode events in either order (the phones are read one by one).
    @Test func aMergeGivesEachPhonesCallItsOwnModeEventAfterThatPhonesEvents() async throws {
        let rig = try Rig()
        let log = EventLog(rig.accounts)
        rig.coreA.send(ringing(1))
        rig.coreB.send(ringing(1))
        await until { rig.phoneA.calls.count == 1 && rig.phoneB.calls.count == 1 }
        rig.bridge.send(mode: .merged, for: 101)
        rig.bridge.send(mode: .merged, for: 102)
        let merged = await log.wait(2) { if case .mode(_, .merged) = $0.kind { true } else { false } }
        #expect(Set(merged.map(\.account.user)) == ["1111", "1112"])
        #expect(rig.phoneA.calls.first?.mode == .merged && rig.phoneB.calls.first?.mode == .merged)
    }

    /// The Core may name a phone before its key is known to the SDK; the mode is kept and applied once it is.
    @Test func aModeThatNamesAPhoneBeforeItsKeyIsKnownIsKeptForThatPhone() async throws {
        let core = FakeCore(phoneKey: 101)
        let bridge = FakeBridge()
        let accounts = Accounts(bridge: bridge, media: .custom) { _ throws(PhoneError) in
            bridge.send(mode: .merged, for: 101)  // while the Core starts the phone, before `add` knows its key
            return core
        }
        let phone = try accounts.add(Phone.Account(user: "1111", password: "x", domain: "pbx.test"))
        core.send(ringing(1))
        await until { phone.calls.first?.mode == .merged }
        #expect(phone.calls.first?.mode == .merged)
    }

    // MARK: Review fixes of 7ec0fd8

    private func cores(_ list: [any CoreBridging]) -> (@MainActor (Phone.Account) throws(PhoneError) -> any CoreBridging) {
        final class Queue: @unchecked Sendable { var list: [any CoreBridging]; init(_ l: [any CoreBridging]) { list = l } }
        let queue = Queue(list)
        return { _ throws(PhoneError) in queue.list.removeFirst() }
    }

    private func account(_ user: String) -> Phone.Account { Phone.Account(user: user, password: "x", domain: "pbx.test") }

    /// A phone the app stopped, then a new phone that got the same pointer, then the old one removed: the new
    /// phone keeps its route.
    @Test func removingAStoppedPhoneDoesNotTakeTheRouteOfThePhoneThatReusedItsKey() async throws {
        let (oldCore, newCore) = (FakeCore(phoneKey: 101), FakeCore(phoneKey: 101))
        let bridge = FakeBridge()
        let accounts = Accounts(bridge: bridge, media: .custom, drivers: .system, makeCore: cores([oldCore, newCore]))
        let old = try accounts.add(account("1111"))
        await old.stop()
        let fresh = try accounts.add(account("1112"))
        await accounts.remove(account("1111"))

        newCore.send(ringing(1))
        await until { fresh.calls.count == 1 }
        bridge.send(mode: .private, for: 101)
        await until { fresh.calls.first?.mode == .private }
        #expect(fresh.calls.first?.mode == .private, "the new phone lost its modes")
    }

    @Test func aPhoneAddedBetweenTheFreeAndTheEndOfARemoveKeepsItsRoute() async throws {
        let oldCore = SlowStopCore(phoneKey: 101)
        let newCore = FakeCore(phoneKey: 101)
        let bridge = FakeBridge()
        let accounts = Accounts(bridge: bridge, media: .custom, drivers: .system, makeCore: cores([oldCore, newCore]))
        _ = try accounts.add(account("1111"))
        let removing = Task { @MainActor in await accounts.remove(account("1111")) }
        await Task.yield()
        let fresh = try accounts.add(account("1112"))  // the old phone is freed; the new one has its pointer
        await removing.value
        newCore.send(ringing(1))
        await until { fresh.calls.count == 1 }
        bridge.send(mode: .merged, for: 101)
        await until { fresh.calls.first?.mode == .merged }
        #expect(fresh.calls.first?.mode == .merged, "the new phone lost its modes when the old removal ended")
    }

    /// A mode that names no phone known here is dropped, not kept for whichever phone gets that pointer next.
    @Test func aModeForNoKnownPhoneIsDroppedAndNeverReachesALaterPhoneWithThatKey() async throws {
        let core = FakeCore(phoneKey: 101)
        let bridge = FakeBridge()
        let accounts = Accounts(bridge: bridge, media: .custom, drivers: .system, makeCore: cores([core]))
        bridge.send(mode: .merged, for: 101)  // no phone has this key, and none is being started
        let phone = try accounts.add(account("1111"))
        core.send(ringing(1))
        await until { phone.calls.count == 1 }
        try await Task.sleep(for: .milliseconds(50))
        #expect(phone.calls.first?.mode == .idle, "a stale mode reached the new phone")
    }

    /// An `Accounts` that is dropped without `stop` frees its phones (the Bridge's callbacks hold them weakly).
    @Test func anAccountsDroppedWithoutStopFreesItsPhones() async throws {
        weak var weakCore: FakeCore?
        weak var weakPhone: Phone?
        let bridge = FakeBridge()  // outlives the Accounts, with the callbacks it was given
        do {
            let core = FakeCore(phoneKey: 101)
            weakCore = core
            var accounts: Accounts? = Accounts(bridge: bridge, media: .custom, drivers: .system, makeCore: cores([core]))
            weakPhone = try accounts?.add(account("1111"))
            accounts = nil
        }
        await until { weakPhone == nil && weakCore == nil }
        #expect(weakPhone == nil, "the phone is still alive")
        #expect(weakCore == nil, "the Core's phone is still alive")
    }

    @Test func aCallOfARemovedPhoneThatIsGoneIsNoSuchCallAndNotInvalid() async throws {
        let core = FakeCore(phoneKey: 101)
        let bridge = FakeBridge()
        let accounts = Accounts(bridge: bridge, media: .custom, drivers: .system, makeCore: cores([core]))
        weak var weakPhone: Phone?
        var call: Call?
        do {
            let phone = try accounts.add(account("1111"))
            weakPhone = phone
            core.send(ringing(1))
            await until { phone.calls.count == 1 }
            call = phone.calls.first
        }
        await accounts.remove(account("1111"))
        await until { weakPhone == nil }
        try #require(weakPhone == nil, "the phone is still alive, so the case is not made")
        let gone = try #require(call)
        #expect(throws: PhoneError.noSuchCall) { try accounts.hold(gone) }
        #expect(throws: PhoneError.noSuchCall) { try accounts.focus(gone) }
        #expect(throws: PhoneError.noSuchCall) { try accounts.split(gone) }
        #expect(throws: PhoneError.noSuchCall) { try accounts.merge([gone]) }
    }

    /// hold is a Bridge command by call id (`ws_bridge_hold_call`): the Core refuses a call that is not the leg's current
    /// one (`no_such_call`) even when its end is still queued here, and the SDK passes every answer on.
    @Test func holdNamesTheCallAndEveryAnswerOfTheCoreIsPassedOn() async throws {
        let rig = try Rig()
        rig.coreA.send(ringing(1))
        await until { rig.phoneA.calls.count == 1 }
        let call = try #require(rig.phoneA.calls.first)
        try rig.accounts.hold(call)
        #expect(rig.bridge.commands == [.hold(101, call: 1)])

        for error in [PhoneError.noSuchCall, .merged, .wrongState] {
            rig.bridge.refuse(with: error)
            #expect(throws: error) { try rig.accounts.hold(call) }
        }
        rig.bridge.refuse(with: nil)
    }

    /// The same on the real Core: dropping an `Accounts` with a running phone frees (so stops) the phone.
    @Test(.enabled(if: TestServer.current != nil, "run through scripts/with-testproxy.sh to set WISESIP_TEST_SERVER"))
    func anAccountsDroppedWithoutStopFreesItsRealPhone() async throws {
        let server = try #require(TestServer.current)
        let user = TestServer.User(name: server.kind == "testproxy" ? "4" + server.users[0].name : server.users[0].name, password: server.users[0].password)
        weak var weakCore: AnyObject?
        do {
            var accounts: Accounts? = try Accounts(media: .custom)
            let phone = try #require(
                try accounts?.add(Phone.Account(user: user.name, password: user.password, domain: server.host, port: server.port)))
            weakCore = phone.legCore as AnyObject
            #expect(weakCore != nil)
            accounts = nil
        }
        await until { weakCore == nil }
        #expect(weakCore == nil, "the real phone is still running after its Accounts was dropped")
    }

    // MARK: Review fixes of abb785f

    /// hold is always sent, whatever the app sees of the call's mode and hold: no answer is assumed from that view.
    @Test func holdIsAlwaysSentWhateverTheAppSeesOfTheCall() async throws {
        let rig = try Rig()
        rig.coreA.send(ringing(1))
        await until { rig.phoneA.calls.count == 1 }
        let call = try #require(rig.phoneA.calls.first)
        for mode in [LegMode.private, .held, .merged] {
            rig.bridge.send(mode: mode, for: 101)
            await until { call.mode == (mode == .private ? .private : mode == .held ? .held : .merged) }
            try rig.accounts.hold(call)
        }
        #expect(rig.bridge.commands.count == 3, "a hold was not sent: \(rig.bridge.commands)")
    }

    /// A mode for a key that was retired, told while another phone is being started, is dropped, not kept for that phone.
    @Test func aStaleModeOfARetiredKeyDuringAStartDoesNotReachTheNewPhone() async throws {
        let oldCore = SlowStopCore(phoneKey: 101)
        let newCore = FakeCore(phoneKey: 101)
        let bridge = FakeBridge()
        let queue = [oldCore as any CoreBridging, newCore]
        final class Queue: @unchecked Sendable { var list: [any CoreBridging]; var count = 0; init(_ l: [any CoreBridging]) { list = l } }
        let q = Queue(queue)
        let accounts = Accounts(bridge: bridge, media: .custom, drivers: .system) { _ throws(PhoneError) in
            q.count += 1
            if q.count == 2 { bridge.send(mode: .merged, for: 101) }  // told during the start; it names the old leg
            return q.list.removeFirst()
        }
        _ = try accounts.add(account("1111"))
        let removing = Task { @MainActor in await accounts.remove(account("1111")) }
        await Task.yield()
        let fresh = try accounts.add(account("1112"))
        await removing.value
        newCore.send(ringing(1))
        await until { fresh.calls.count == 1 }
        try await Task.sleep(for: .milliseconds(50))
        #expect(fresh.calls.first?.mode == .idle, "a stale mode of the retired key reached the new phone")
    }

    /// The last reference to a phone's Core is never released inside `on_mode`: the router hands the mode to the
    /// phone's queue and holds nothing of the Core while it does.
    @Test func theLastReferenceToACoreIsNotReleasedInsideOnMode() async throws {
        final class Gone: @unchecked Sendable {
            let lock = NSLock()
            private var main: Bool?
            let go = DispatchSemaphore(value: 0)
            private var inside = false
            var entered: Bool { get { lock.withLock { inside } } set { lock.withLock { inside = newValue } } }
            var deinitOnMain: Bool? { get { lock.withLock { main } } set { lock.withLock { main = newValue } } }
        }
        final class LastRef: CoreBridging, @unchecked Sendable {
            let gone: Gone
            init(_ gone: Gone) { self.gone = gone }
            deinit { gone.deinitOnMain = Thread.isMainThread }
            let events: AsyncStream<CoreEvent> = AsyncStream { _ in }
            var phoneKey: UInt { 101 }
            // Delivering a mode takes a while (it blocks here, as a busy queue would).
            var modeSink: @Sendable (LegMode) -> Void {
                let gone = gone
                return { _ in gone.entered = true; _ = gone.go.wait(timeout: .now() + 3) }
            }
            var onAudio: CoreAudioHandler?
            var onVideo: CoreVideoHandler?
            func dial(_ target: String, video: Bool) throws(PhoneError) -> UInt64 { 1 }
            func answer(call: UInt64, video: Bool) throws(PhoneError) {}
            func decline(call: UInt64) throws(PhoneError) {}
            func hangUp(call: UInt64) throws(PhoneError) {}
            func hold(call: UInt64) throws(PhoneError) {}
            func resume(call: UInt64) throws(PhoneError) {}
            func sendDTMF(call: UInt64, digits: String) throws(PhoneError) {}
            func setMuted(_ muted: Bool) throws(PhoneError) {}
            func setCameraEnabled(_ enabled: Bool) throws(PhoneError) {}
            func setInputs(audio: CoreAudioInput, video: CoreVideoInput) {}
            func stats(call: UInt64) async -> CallStats? { nil }
            func stop() async {}
        }
        let gone = Gone()
        let bridge = FakeBridge()
        var accounts: Accounts? = Accounts(bridge: bridge, media: .custom, drivers: .system) { _ throws(PhoneError) in LastRef(gone) }
        try accounts?.add(account("1111"))
        let onMode = bridge.onMode
        let callback = Thread { onMode?(101, .private) }
        callback.start()
        for _ in 0..<300 where !gone.entered { try await Task.sleep(for: .milliseconds(10)) }
        #expect(gone.entered, "the mode never reached the Core's delivery")
        accounts = nil  // the app's last reference goes while the callback is delivering
        try await Task.sleep(for: .milliseconds(300))
        let before = gone.deinitOnMain
        gone.go.signal()
        await until { gone.deinitOnMain != nil }
        #expect(gone.deinitOnMain != nil, "the Core was never released")
        #expect(before == true || gone.deinitOnMain == true, "the Core was released on the Bridge's callback thread")
    }

    /// Every phone is asked to stop at once and then all are waited for: four phones whose stop takes 300 ms each end the
    /// `Accounts.stop` in about 300 ms, not 1.2 s; the phones are stopped before the Bridge.
    @Test func accountsStopAsksEveryPhoneToStopAtOnce() async throws {
        let cores = (0..<4).map { SlowStopCore(phoneKey: UInt(201 + $0)) }
        let bridge = FakeBridge()
        let accounts = Accounts(bridge: bridge, media: .custom, drivers: .system, makeCore: self.cores(cores))
        for index in 0..<4 { _ = try accounts.add(account("20\(index)")) }
        bridge.watch([])
        let began = ContinuousClock.now
        #expect(await accounts.stop() == nil)
        let took = began.duration(to: .now)
        #expect(took < .milliseconds(900), "four stops of 300 ms took \(took): they were done one after another")
        #expect(cores.allSatisfy { $0.inner.commands.contains(.stop) })
        #expect(bridge.stopCount == 1)
    }

    /// A remove that begins while `stop` waits for another remove is waited for too: the Bridge is stopped after every
    /// phone, so its stop is never refused with `.wrongState` for a phone still stopping. (Chosen: stop waits until no
    /// remove is left; a remove during a stop is allowed, as R11 says nothing against it.)
    @Test(arguments: ["remove then stop", "remove, stop, remove", "stop, remove during the phone stops", "stop then remove"])
    func stopAndRemoveInEveryOrderStopThePhonesBeforeTheBridge(order: String) async throws {
        let cores = (0..<2).map { SlowStopCore(phoneKey: UInt(301 + $0)) }
        let bridge = FakeBridge()
        let accounts = Accounts(bridge: bridge, media: .custom, drivers: .system, makeCore: self.cores(cores))
        _ = try accounts.add(account("3001"))
        _ = try accounts.add(account("3002"))
        bridge.watch(cores.map(\.inner))
        var result: PhoneError?
        switch order {
        case "remove then stop":
            let first = Task { @MainActor in await accounts.remove(account("3001")) }
            await Task.yield()
            result = await accounts.stop()
            await first.value
        case "remove, stop, remove":
            let first = Task { @MainActor in await accounts.remove(account("3001")) }
            await Task.yield()
            let stopping = Task { @MainActor in await accounts.stop() }
            try await Task.sleep(for: .milliseconds(150))
            let second = Task { @MainActor in await accounts.remove(account("3002")) }  // begins while stop waits
            result = await stopping.value
            await second.value
        case "stop, remove during the phone stops":
            let stopping = Task { @MainActor in await accounts.stop() }
            try await Task.sleep(for: .milliseconds(100))
            let removing = Task { @MainActor in await accounts.remove(account("3002")) }
            result = await stopping.value
            await removing.value
        default:
            result = await accounts.stop()
            await accounts.remove(account("3001"))
        }
        #expect(result == nil, "\(order): the stop answered \(String(describing: result))")
        #expect(
            cores.allSatisfy { $0.inner.commands.contains(.stop) }, "\(order): a phone was not stopped when the Bridge was")
        // The Bridge was stopped after every phone had stopped (a SlowStopCore records its stop when it returns).
        #expect(bridge.stopCount == 1, "\(order): \(bridge.stopCount) Bridge stops")
        #expect(bridge.phonesStoppedFirst == true, "\(order): the Bridge was stopped while a phone still stopped")
    }

    /// A merge with several causes of refusal gives the same error wherever the calls are in the list: foreign first
    /// (`invalid_argument`), then `stopped`, then `no_such_call`; every pair and triple, in every order.
    @Test func theErrorOfAMergeWithSeveralCausesDoesNotDependOnTheOrderOfTheList() async throws {
        let rig = try Rig()
        rig.coreA.send(ringing(1))
        rig.coreB.send(ringing(1))
        await until { rig.phoneA.calls.count == 1 && rig.phoneB.calls.count == 1 }
        let ended = try #require(rig.phoneA.calls.first)
        rig.coreA.send(.call(.ended, .fake(id: 1, direction: .incoming, state: .ended, end: .remoteHangup)))
        await until { isEnded(ended) }
        rig.coreA.send(ringing(2))  // A goes on with another call: `ended` is not its current call and has ended
        await until { rig.phoneA.calls.first?.id == 2 }
        let good = try #require(rig.phoneA.calls.first)
        let stoppedPhone = try #require(rig.phoneB.calls.first)
        await rig.phoneB.stop()  // B stopped by the app and still listed
        let foreign = Call(id: 1, direction: .outgoing, remote: "1", state: .active, hasVideo: false, core: FakeCore())

        let causes: [(String, Call, PhoneError)] = [
            ("foreign", foreign, .invalidArgument), ("stopped", stoppedPhone, .stopped), ("ended", ended, .noSuchCall),
        ]
        func orders(_ items: [(String, Call, PhoneError)]) -> [[(String, Call, PhoneError)]] {
            if items.count <= 1 { return [items] }
            return items.indices.flatMap { index in
                orders(items.enumerated().filter { $0.offset != index }.map(\.element)).map { [items[index]] + $0 }
            }
        }
        // Every subset of two or three causes, with a good call at the front, in the middle or not there, in every order.
        let subsets: [[(String, Call, PhoneError)]] = [
            [causes[0], causes[1]], [causes[0], causes[2]], [causes[1], causes[2]], causes,
        ]
        for subset in subsets {
            let want = subset.map(\.2).min { rankOf($0) < rankOf($1) }!
            for order in orders(subset) {
                for withGood in [false, true] {
                    let list = (withGood ? [good] : []) + order.map(\.1)
                    let names = order.map(\.0).joined(separator: ",")
                    #expect(throws: want) { try rig.accounts.merge(list) }
                    if !withGood { continue }
                    #expect(throws: want) { try rig.accounts.merge(order.map(\.1) + [good]) }
                    _ = names
                }
            }
        }
        #expect(rig.bridge.commands.isEmpty, "a merge reached the Bridge: \(rig.bridge.commands)")
    }

    private func rankOf(_ error: PhoneError) -> Int { error == .invalidArgument ? 0 : error == .stopped ? 1 : 2 }
}
