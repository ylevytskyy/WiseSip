import AVFoundation
import CoreVideo
import Foundation
import Testing

@testable import WiseSip

/// The Core's R15 (nothing old is sent: it clears the picture slots when a call's media starts), seen from here. The
/// Core has ended call 1 and the SDK has not read it (its events are held back from the end of call 1 until call 2 is up;
/// the main actor is not blocked, because other tests that measure time run beside this one). Pictures are pushed
/// meanwhile, and the far end of call 2 must see none of them. Real Core.
private let server = TestServer.current

@MainActor private func until(_ condition: @MainActor () -> Bool, tries: Int = 600) async {
    for _ in 0..<tries where !condition() { try? await Task.sleep(for: .milliseconds(10)) }
}

private func solid(_ level: UInt8) -> CVPixelBuffer {
    var b: CVPixelBuffer?
    CVPixelBufferCreate(nil, 320, 240, kCVPixelFormatType_32BGRA, nil, &b)
    let p = b!
    CVPixelBufferLockBaseAddress(p, [])
    let base = CVPixelBufferGetBaseAddress(p)!.assumingMemoryBound(to: UInt8.self)
    for i in 0..<(CVPixelBufferGetBytesPerRow(p) * 240) { base[i] = i % 4 == 3 ? 255 : level }
    CVPixelBufferUnlockBaseAddress(p, [])
    return p
}

/// The grey level a received picture was made with, from the mean of its luma.
private func level(_ frame: VideoFrame) -> Int? {
    guard let b = frame.makePixelBuffer() else { return nil }
    CVPixelBufferLockBaseAddress(b, .readOnly)
    defer { CVPixelBufferUnlockBaseAddress(b, .readOnly) }
    guard let base = CVPixelBufferGetBaseAddressOfPlane(b, 0) else { return nil }
    let w = CVPixelBufferGetWidthOfPlane(b, 0), h = CVPixelBufferGetHeightOfPlane(b, 0), row = CVPixelBufferGetBytesPerRowOfPlane(b, 0)
    var sum = 0, n = 0
    for y in stride(from: 0, to: h, by: 16) {
        for x in stride(from: 0, to: w, by: 16) { sum += Int(base.advanced(by: y * row + x).assumingMemoryBound(to: UInt8.self).pointee); n += 1 }
    }
    return n == 0 ? nil : Int((Double(sum) / Double(n) - 16) * 255 / 219)
}

private final class FarEnd: @unchecked Sendable {
    let core: CoreBridge
    private let lock = NSLock()
    private var seen: [Int] = [], up = false, active: UInt64?
    init(_ s: TestServer, _ user: String) throws {
        core = try CoreBridge(config: CoreConfig(user: user, password: "x", domain: s.host, port: s.port))
        core.onVideo = { [weak self] _, frame in if let l = level(VideoFrame(core: frame)) { self?.add(l) } }
        let core = core
        Task.detached { [weak self] in for await i in core.inputs { if case .event(let e) = i { self?.handle(e) } } }
    }
    private func add(_ l: Int) { lock.withLock { seen.append(l) } }
    private func handle(_ e: CoreEvent) {
        if e.kind == .registration, e.registration.state == .registered { lock.withLock { up = true } }
        guard e.kind == .call, let c = e.call else { return }
        if c.state == .incoming { try? core.answer(call: c.id, video: true) }
        lock.withLock { if c.state == .active { active = c.id }; if c.state == .ended, active == c.id { active = nil } }
    }
    var registered: Bool { lock.withLock { up } }
    var activeCall: UInt64? { lock.withLock { active } }
    func hangUp() { if let id = activeCall { try? core.hangUp(call: id) } }
    /// The levels seen since the last take.
    func take() -> [Int] { lock.withLock { defer { seen = [] }; return seen } }
}

/// The real core, whose events (and modes) can be held back from the phone, in their order.
private final class HeldEvents: CoreBridging, @unchecked Sendable {
    let inner: CoreBridge
    let inputs: AsyncStream<CoreInput>
    private let held = Held()
    private final class Held: @unchecked Sendable {
        private let lock = NSLock()
        private var value = false
        var on: Bool { get { lock.withLock { value } } set { lock.withLock { value = newValue } } }
    }

    init(_ inner: CoreBridge) {
        self.inner = inner
        let (stream, continuation) = AsyncStream.makeStream(of: CoreInput.self)
        inputs = stream
        let (source, held) = (inner.inputs, held)
        Task.detached {
            for await input in source {
                while held.on { try? await Task.sleep(for: .milliseconds(2)) }
                continuation.yield(input)
            }
            continuation.finish()
        }
    }

    func hold(_ on: Bool) { held.on = on }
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
    func pushAudio(_ buffer: AVAudioPCMBuffer) throws(PhoneError) { try inner.pushAudio(buffer) }
    func pushVideo(_ pixelBuffer: CVPixelBuffer, rotation: Int) throws(PhoneError) {
        try inner.pushVideo(pixelBuffer, rotation: rotation)
    }
    func stats(call: UInt64) async -> CallStats? { await inner.stats(call: call) }
    func stop() async { await inner.stop() }
}

private final class HeldCores: @unchecked Sendable { var first: HeldEvents? }

private final class Feed: CameraDriving, @unchecked Sendable {
    private let lock = NSLock()
    private var current: FrameSink?
    var sink: FrameSink? { lock.withLock { current } }
    func start(into sink: @escaping FrameSink) async throws { lock.withLock { current = sink } }
    func stop() {}
    var session: AVCaptureSession? { nil }
}

@MainActor @Suite(.serialized) struct AccountsPictureRaceTests {
    @Test(.enabled(if: server != nil)) func theFarEndOfTheNextCallSeesNoPictureOfTheTimeBetweenTwoCalls() async throws {
        try #require(DeviceHooks.guardIsOn)
        let s = try #require(server)
        let feed = Feed(), made = HeldCores()
        let bridge = try BridgeCore(playbackRate: 8000)
        let accounts = Accounts(
            bridge: bridge, media: .automatic,
            drivers: MediaDrivers(audio: { SilentAudio() }, camera: { feed })
        ) { a throws(PhoneError) in
            let core = HeldEvents(
                try CoreBridge(
                    config: CoreConfig(
                        user: a.user, password: a.password, domain: a.domain, port: a.port, bridge: bridge.handle)))
            if made.first == nil { made.first = core }
            return core
        }
        func acc(_ u: String) -> Phone.Account { Phone.Account(user: "2441" + u, password: "x", domain: s.host, port: s.port) }
        let accA = acc("01"), accB = acc("02")
        let a = try accounts.add(accA), b = try accounts.add(accB)
        let farA = try FarEnd(s, "244111"), farA2 = try FarEnd(s, "244112"), farB = try FarEnd(s, "244113")
        await until { [a, b].allSatisfy { if case .registered = $0.registration { true } else { false } } && farA.registered && farA2.registered && farB.registered }

        let events = try #require(made.first)  // A's
        func wait(_ ms: Int, _ done: @MainActor () -> Bool) async -> Bool {
            for _ in 0..<(ms / 5) where !done() { try? await Task.sleep(for: .milliseconds(5)) }
            return done()
        }
        func push(_ mark: Int, _ n: Int) async {
            for _ in 0..<n { feed.sink?(solid(UInt8(mark)), 0); try? await Task.sleep(for: .milliseconds(70)) }
            try? await Task.sleep(for: .milliseconds(250))
        }
        // B has a video call so that the camera runs for the whole test.
        let callB = try accounts.startCall(from: accB, to: "244113", video: true)
        await until { callB.mode == .private }
        var old = 0, rounds = 0, notUp = 0
        var seen: [[Int]] = []
        for _ in 0..<8 {
            let one = try accounts.startCall(from: accA, to: "244111", video: true)
            await until { one.mode == .private && farA.activeCall != nil }
            await push(80, 5)
            _ = (farA.take(), farA2.take())
            // A reads no event from the end of call 1 until call 2 has been up for a while.
            events.hold(true)
            farA.hangUp()
            _ = await wait(2000) { farA.activeCall == nil }
            try await Task.sleep(for: .milliseconds(150))
            #expect(a.calls.contains { $0 === one && $0.state == .active }, "A has read the end of call 1")
            for _ in 0..<3 {  // pictures in between: the old ones
                feed.sink?(solid(240), 0)
                try await Task.sleep(for: .milliseconds(40))
            }
            var two: Call?
            _ = await wait(1500) {
                if two == nil { two = try? accounts.startCall(from: accA, to: "244112", video: true) }
                return two != nil
            }
            guard let two, await wait(3000, { farA2.activeCall != nil }) else {
                notUp += 1
                events.hold(false)
                await until { a.calls.isEmpty }
                continue
            }
            try await Task.sleep(for: .milliseconds(900))
            events.hold(false)
            let got = farA2.take()
            seen.append(got)
            rounds += 1
            if got.contains(where: { $0 >= 200 }) { old += 1 }
            await until { two.mode == .private }
            try? two.hangUp()
            await until { a.calls.isEmpty && farA2.activeCall == nil }
        }
        #expect(rounds >= 6, "only \(rounds) rounds were set up (\(notUp) not)")
        #expect(old == 0, "the far end of call 2 saw an old picture in \(old) of \(rounds) rounds: \(seen)")
        await farA.core.stop()
        await farA2.core.stop()
        await farB.core.stop()
        _ = await accounts.stop()
    }
}
