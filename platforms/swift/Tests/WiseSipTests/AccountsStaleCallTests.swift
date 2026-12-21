import AVFoundation
import Foundation
import Testing

@testable import WiseSip

/// A phone's Core whose events are held back from the SDK from the end of one call on (and released when the test
/// says): the SDK still takes that call for live, while the Core has gone on to the phone's next call. It only sits
/// between the real `CoreBridge` and the `Phone`; the native side is the real library.
private final class GatedCore: CoreBridging, @unchecked Sendable {
    let inner: CoreBridge
    let inputs: AsyncStream<CoreInput>
    private let out: AsyncStream<CoreInput>.Continuation
    private let lock = NSLock()
    private var armed: UInt64?
    private var holding = false
    private var released = false
    private var buffer: [CoreInput] = []
    private var pump: Task<Void, Never>?

    init(_ inner: CoreBridge) {
        self.inner = inner
        (inputs, out) = AsyncStream.makeStream(bufferingPolicy: .unbounded)
        let source = inner.inputs
        let out = out
        pump = Task { [weak self] in
            for await input in source { self?.forward(input) }
            self?.release()
            out.finish()
        }
    }

    /// From the end of call `id` on, nothing reaches the SDK until `release`.
    func hold(endOf id: UInt64) { lock.withLock { armed = id } }
    var isHolding: Bool { lock.withLock { holding } }

    func release() {
        lock.withLock {
            released = true
            for input in buffer { out.yield(input) }
            buffer = []
        }
    }

    private func forward(_ input: CoreInput) {
        lock.withLock {
            if !released, !holding, case .event(let event) = input, event.kind == .call, let call = event.call,
                call.state == .ended, call.id == armed
            {
                holding = true
            }
            if holding && !released { buffer.append(input) } else { out.yield(input) }
        }
    }

    var events: AsyncStream<CoreEvent> { inputs.eventsOnly }
    var modeSink: @Sendable (LegMode) -> Void { inner.modeSink }
    var phoneKey: UInt { inner.phoneKey }
    func withPhoneKey<T>(_ body: (UInt) -> T) throws(PhoneError) -> T { try inner.withPhoneKey(body) }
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
    func setMuted(_ muted: Bool) throws(PhoneError) { try inner.setMuted(muted) }
    func setCameraEnabled(_ enabled: Bool) throws(PhoneError) { try inner.setCameraEnabled(enabled) }
    func setInputs(audio: CoreAudioInput, video: CoreVideoInput) { inner.setInputs(audio: audio, video: video) }
    func stats(call: UInt64) async -> CallStats? { await inner.stats(call: call) }
    func stop() async { await inner.stop() }
}

private final class Peak: @unchecked Sendable {
    private let lock = NSLock()
    private var peak = 0
    func add(_ buffer: AVAudioPCMBuffer) {
        guard let samples = buffer.int16ChannelData else { return }
        var most = 0
        for index in 0..<Int(buffer.frameLength) { most = max(most, abs(Int(samples[0][index]))) }
        lock.withLock { peak = max(peak, most) }
    }
    func take() -> Int { lock.withLock { defer { peak = 0 }; return peak } }
}

@MainActor private func until(_ condition: @MainActor () -> Bool, tries: Int = 500) async {
    for _ in 0..<tries where !condition() { try? await Task.sleep(for: .milliseconds(10)) }
}

/// The race of M13.11 on the real library, for each routing command: the end of call 1 is still held back in the SDK
/// while the Core has gone on to call 2 of the same phone, and the app names call 1. The Core refuses it
/// (`no_such_call`) and call 2's mode, SIP hold and microphone are what they were.
@MainActor @Suite(.serialized) struct AccountsStaleCallTests {
    private struct Stage {
        let accounts: Accounts
        let bridge: BridgeCore
        let gate: GatedCore
        let phoneA: Phone
        let phoneB: Phone
        let call1: Call
        let call2: Call
        let callB: Call
        let heard2: Peak
        let farB: Phone
        let farA: Phone
        let farA2: Phone
    }

    private func stage(_ server: TestServer) async throws -> Stage {
        func account(_ tag: String) -> Phone.Account {
            Phone.Account(user: "2" + tag, password: server.users[0].password, domain: server.host, port: server.port)
        }
        let bridge = try BridgeCore(playbackRate: 8000, toneHz: 1000)
        final class Box: @unchecked Sendable { var gate: GatedCore? }
        let box = Box()
        let accounts = Accounts(bridge: bridge, media: .custom) { a throws(PhoneError) in
            let core = try CoreBridge(
                config: CoreConfig(
                    user: a.user, password: a.password, domain: a.domain, port: a.port, bridge: bridge.handle))
            guard a.user == "2101" else { return core }
            let gate = GatedCore(core)
            box.gate = gate
            return gate
        }
        let me = account("101"), b = account("102")
        let phoneA = try accounts.add(me), phoneB = try accounts.add(b)
        let farA = try Phone(account: account("201"), media: .custom)
        let farA2 = try Phone(account: account("202"), media: .custom)
        let farB = try Phone(account: account("203"), media: .custom)
        let heard2 = Peak()
        farA2.onAudio = { heard2.add($0) }
        await until {
            [phoneA, phoneB, farA, farA2, farB].allSatisfy { if case .registered = $0.registration { true } else { false } }
        }
        let gate = try #require(box.gate)

        let call1 = try accounts.startCall(from: me, to: "2201", video: false)
        await until { farA.incomingCall != nil }
        try farA.incomingCall?.answer(video: false)
        await until { call1.mode == .private }
        let callB = try accounts.startCall(from: b, to: "2203", video: false)
        await until { farB.incomingCall != nil }
        try farB.incomingCall?.answer(video: false)
        await until { callB.mode == .private && call1.mode == .held }

        // The end of call 1 reaches the Core, and is held back from the SDK; call 2 of the phone comes up behind it.
        gate.hold(endOf: call1.id)
        try farA.activeCall?.hangUp()
        await until { gate.isHolding }
        try #require(gate.isHolding, "the end of call 1 did not reach the gate")
        var call2: Call?
        for _ in 0..<300 where call2 == nil {
            do throws(PhoneError) { call2 = try accounts.startCall(from: me, to: "2202", video: false) } catch {
                try await Task.sleep(for: .milliseconds(10))
            }
        }
        let second = try #require(call2, "the phone could not dial its second call")
        await until { farA2.incomingCall != nil }
        try farA2.incomingCall?.answer(video: false)
        await until { farA2.activeCall?.state == .active }
        try await Task.sleep(for: .milliseconds(400))
        try #require(call1.state == .active, "the SDK was told that call 1 ended")
        return Stage(
            accounts: accounts, bridge: bridge, gate: gate, phoneA: phoneA, phoneB: phoneB, call1: call1, call2: second,
            callB: callB, heard2: heard2, farB: farB, farA: farA, farA2: farA2)
    }

    private func finish(_ stage: Stage) async {
        stage.gate.release()
        await stage.farA.stop()
        await stage.farA2.stop()
        await stage.farB.stop()
        _ = await stage.accounts.stop()
    }

    private func catchUp(_ stage: Stage) async throws {
        stage.gate.release()
        await until { stage.call2.state == .active && stage.call1.state != .active }
        try await Task.sleep(for: .milliseconds(700))
    }

    @Test(.enabled(if: TestServer.current != nil)) func holdOfAnEndedCallLeavesTheNextCallAlone() async throws {
        try #require(DeviceHooks.guardIsOn)
        let s = try await stage(try #require(TestServer.current))
        _ = s.heard2.take()
        #expect(throws: PhoneError.noSuchCall) { try s.accounts.hold(s.call1) }
        try await catchUp(s)
        #expect(s.call2.mode == .private, "call 2 is \(s.call2.mode), the hold of call 1 acted on it")
        #expect(!s.call2.isOnHold, "call 2 was put on hold at SIP")
        _ = s.heard2.take()
        try await Task.sleep(for: .milliseconds(500))
        #expect(s.heard2.take() > 0, "the far end of call 2 hears nothing")
        await finish(s)
    }

    @Test(.enabled(if: TestServer.current != nil)) func focusOfAnEndedCallLeavesTheNextCallAlone() async throws {
        try #require(DeviceHooks.guardIsOn)
        let s = try await stage(try #require(TestServer.current))
        try s.bridge.hold(s.phoneA.legCore, call: s.call2.id)  // call 2 is held at the Core (the SDK has not been told)
        try await Task.sleep(for: .milliseconds(300))
        #expect(throws: PhoneError.noSuchCall) { try s.accounts.focus(s.call1) }
        try await catchUp(s)
        #expect(s.call2.mode == .held, "call 2 is \(s.call2.mode), the focus of call 1 acted on it")
        _ = s.heard2.take()
        try await Task.sleep(for: .milliseconds(500))
        #expect(s.heard2.take() == 0, "the far end of call 2 hears the microphone")
        await finish(s)
    }

    @Test(.enabled(if: TestServer.current != nil)) func splitOfAnEndedCallLeavesTheNextCallAlone() async throws {
        try #require(DeviceHooks.guardIsOn)
        let s = try await stage(try #require(TestServer.current))
        try s.bridge.merge([s.phoneA.legCore, s.phoneB.legCore], calls: [s.call2.id, s.callB.id])  // call 2 merged with B's
        try await Task.sleep(for: .milliseconds(300))
        #expect(throws: PhoneError.noSuchCall) { try s.accounts.split(s.call1) }
        try await catchUp(s)
        #expect(s.call2.mode == .merged, "call 2 is \(s.call2.mode), the split of call 1 acted on it")
        #expect(s.callB.mode == .merged, "B's call is \(s.callB.mode)")
        await finish(s)
    }

    @Test(.enabled(if: TestServer.current != nil)) func mergeWithAnEndedCallLeavesTheNextCallAndTheOtherPhoneAlone() async throws {
        try #require(DeviceHooks.guardIsOn)
        let s = try await stage(try #require(TestServer.current))
        #expect(throws: PhoneError.noSuchCall) { try s.accounts.merge([s.call1, s.callB]) }
        try await catchUp(s)
        #expect(s.call2.mode != .merged, "call 2 is \(s.call2.mode), the merge with call 1 acted on it")
        #expect(s.callB.mode != .merged, "B's call is \(s.callB.mode)")
        await finish(s)
    }
}
