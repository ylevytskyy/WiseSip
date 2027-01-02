import AVFoundation
import CoreVideo
import Foundation
import Testing

@testable import WiseSip

/// R17: a device that is slow, hangs or refuses must not freeze the main actor, and must not be listened to once its
/// closing has begun. The fakes here hang in `stop()` (as `AVAudioEngine.stop` or `AVCaptureSession.stopRunning` may); a
/// watchdog on another thread frees them after a limit, so that a freeze fails the test instead of hanging it. The limit is
/// long: a freeze lasts until the watchdog, and a busy machine may need seconds to get a turn on the main actor.

private final class Log: @unchecked Sendable {
    private let lock = NSLock()
    private var items: [String] = []
    func add(_ item: String) { lock.withLock { items.append(item) } }
    var all: [String] { lock.withLock { items } }
    func count(_ item: String) -> Int { lock.withLock { items.filter { $0 == item }.count } }
}

/// How a fake device behaves when it is stopped (or started).
private final class Behaviour: @unchecked Sendable {
    enum Stop { case quick, slow, hang }
    private let lock = NSLock()
    private var stopMode = Stop.quick
    private var released = false
    private var refusals = 0
    func set(_ mode: Stop) { lock.withLock { stopMode = mode; released = false } }
    var mode: Stop { lock.withLock { stopMode } }
    func release() { lock.withLock { released = true } }
    var isReleased: Bool { lock.withLock { released } }
    /// The next `count` starts throw.
    func refuseStarts(_ count: Int) { lock.withLock { refusals = count } }
    func takeRefusal() -> Bool { lock.withLock { if refusals > 0 { refusals -= 1; return true }; return false } }
}

private final class FakeMic: AudioDriving, @unchecked Sendable {
    let log: Log, behaviour: Behaviour
    private let lock = NSLock()
    private var current: (@Sendable (AVAudioPCMBuffer) -> Void)?
    init(_ log: Log, _ behaviour: Behaviour) { self.log = log; self.behaviour = behaviour }
    var sink: (@Sendable (AVAudioPCMBuffer) -> Void)? {
        get { lock.withLock { current } }
        set { lock.withLock { current = newValue } }
    }
    func start(microphone: Bool, into sink: @escaping MicrophoneSink) async throws {
        self.sink = sink
        log.add("audio start")
        if behaviour.takeRefusal() { throw AudioIOError.microphoneAccessDenied }
    }
    func stop() {
        log.add("audio stop begin")
        switch behaviour.mode {
        case .quick: break
        case .slow: Thread.sleep(forTimeInterval: 5)
        case .hang: while !behaviour.isReleased { Thread.sleep(forTimeInterval: 0.002) }
        }
        log.add("audio stop end")
    }
    func play(_ samples: [Int16]) {}
}

private final class FakeLens: CameraDriving, @unchecked Sendable {
    let log: Log, behaviour: Behaviour
    private let lock = NSLock()
    private var current: (@Sendable (CVPixelBuffer, Int) -> Void)?
    init(_ log: Log, _ behaviour: Behaviour) { self.log = log; self.behaviour = behaviour }
    var sink: (@Sendable (CVPixelBuffer, Int) -> Void)? {
        get { lock.withLock { current } }
        set { lock.withLock { current = newValue } }
    }
    func start(into sink: @escaping FrameSink) async throws {
        self.sink = sink
        log.add("camera start")
        if behaviour.takeRefusal() { throw CameraError.accessDenied }
    }
    func stop() {
        log.add("camera stop begin")
        switch behaviour.mode {
        case .quick: break
        case .slow: Thread.sleep(forTimeInterval: 5)
        case .hang: while !behaviour.isReleased { Thread.sleep(forTimeInterval: 0.002) }
        }
        log.add("camera stop end")
    }
    var session: AVCaptureSession? { nil }
}

/// A Bridge that counts the microphone buffers it is given.
private final class CountingBridge: BridgeBridging, @unchecked Sendable {
    private let lock = NSLock()
    private var pushed = 0
    var count: Int { lock.withLock { pushed } }
    var onAudio: BridgeAudioHandler?
    var onMode: BridgeModeHandler?
    func pushAudio(_ buffer: AVAudioPCMBuffer) throws(PhoneError) { lock.withLock { pushed += 1 } }
    func focus(_ phone: any CoreBridging, call: UInt64) throws(PhoneError) {}
    func hold(_ phone: any CoreBridging, call: UInt64) throws(PhoneError) {}
    func split(_ phone: any CoreBridging, call: UInt64) throws(PhoneError) {}
    func merge(_ phones: [any CoreBridging], calls: [UInt64]) throws(PhoneError) {}
    func stop() async throws(PhoneError) {}
}

/// A phone's Core that counts the microphone buffers and pictures it is given, and does the rest as a `FakeCore`.
private final class CountingCore: CoreBridging, @unchecked Sendable {
    let inner = FakeCore()
    private let lock = NSLock()
    private var counts = (audio: 0, video: 0)
    var audio: Int { lock.withLock { counts.audio } }
    var video: Int { lock.withLock { counts.video } }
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
    func pushAudio(_ buffer: AVAudioPCMBuffer) throws(PhoneError) { lock.withLock { counts.audio += 1 } }
    func pushVideo(_ pixelBuffer: CVPixelBuffer, rotation: Int) throws(PhoneError) { lock.withLock { counts.video += 1 } }
    func stats(call: UInt64) async -> CallStats? { nil }
    func stop() async { await inner.stop() }
}

/// Frees the hung devices after `seconds` and says that it had to: the main actor was frozen that long.
private final class Watchdog: @unchecked Sendable {
    private let lock = NSLock()
    private var done = false, tripped = false
    init(seconds: Double, release: @escaping @Sendable () -> Void) {
        DispatchQueue.global().asyncAfter(deadline: .now() + seconds) { [self] in
            let trip = lock.withLock { () -> Bool in if done { return false }; tripped = true; return true }
            if trip { release() }
        }
    }
    func finish() { lock.withLock { done = true } }
    var fired: Bool { lock.withLock { tripped } }
}

private func buffer() -> AVAudioPCMBuffer {
    let format = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 48000, channels: 1, interleaved: true)!
    let b = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 960)!
    b.frameLength = 960
    return b
}

private func picture() -> CVPixelBuffer {
    var b: CVPixelBuffer?
    CVPixelBufferCreate(nil, 16, 16, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, nil, &b)
    return b!
}

@MainActor private func until(_ condition: @MainActor () -> Bool, tries: Int = 400) async {
    for _ in 0..<tries where !condition() { try? await Task.sleep(for: .milliseconds(5)) }
}

@MainActor @Suite(.serialized) struct MediaCloseTests {
    @MainActor private struct Rig {
        let accounts: Accounts
        let bridge = CountingBridge()
        let core = FakeCore(phoneKey: 101)
        let audio: FakeMic, camera: FakeLens
        let audioBehaviour = Behaviour(), cameraBehaviour = Behaviour()
        let log = Log()
        let account = Phone.Account(user: "A", password: "x", domain: "pbx.test")
        let phone: Phone

        init() throws {
            audio = FakeMic(log, audioBehaviour)
            camera = FakeLens(log, cameraBehaviour)
            let (audio, camera, core) = (audio, camera, core)
            accounts = Accounts(
                bridge: bridge, media: .automatic,
                drivers: MediaDrivers(audio: { audio }, camera: { camera })
            ) { _ throws(PhoneError) in core }
            phone = try accounts.add(account)
        }

        func releaseAll() { audioBehaviour.release(); cameraBehaviour.release() }

        /// A video call up on the phone, and the devices started.
        func activate(id: UInt64 = 1) async {
            core.send(.call(.created, .fake(id: id, direction: .incoming, state: .active, video: true)))
            await until { log.count("audio start") >= 1 && log.count("camera start") >= 1 }
        }
    }

    /// Each way the devices are closed answers at once while their stop hangs, and takes nothing from them afterwards.
    @Test(arguments: ["accounts stop", "remove", "hang-up", "drop"])
    func aHangingDeviceStopDoesNotFreezeTheMainActorAndNothingIsTakenFromTheDevice(how: String) async throws {
        try #require(DeviceHooks.guardIsOn)
        var rig: Rig? = try Rig()
        // Everything the test needs after the Accounts may be gone is taken out of the rig first.
        let (bridge, core, phone, log, account) = (rig!.bridge, rig!.core, rig!.phone, rig!.log, rig!.account)
        let (audioBehaviour, cameraBehaviour, audio) = (rig!.audioBehaviour, rig!.cameraBehaviour, rig!.audio)
        audioBehaviour.set(.hang)
        cameraBehaviour.set(.hang)
        await rig!.activate()
        try #require(log.count("audio start") == 1 && log.count("camera start") == 1, "the devices did not start")
        let micSink = try #require(audio.sink)
        await until {  // (what comes before the start has returned is dropped)
            if bridge.count == 0 { micSink(buffer()) }
            return bridge.count == 1
        }
        try #require(bridge.count == 1, "the microphone was not listened to while the device ran")

        let watchdog = Watchdog(seconds: 15) { audioBehaviour.release(); cameraBehaviour.release() }
        switch how {
        case "accounts stop": _ = await rig!.accounts.stop()
        case "remove": await rig!.accounts.remove(account)
        case "hang-up":
            core.send(.call(.ended, .fake(id: 1, direction: .incoming, state: .ended, end: .remoteHangup)))
            await until { phone.calls.isEmpty }
        default:
            rig = nil  // the Accounts is dropped: its devices are stopped from its deinit
        }
        try await Task.sleep(for: .milliseconds(300))
        watchdog.finish()
        #expect(!watchdog.fired, "\(how): the main actor was frozen by a device that hangs in stop()")
        // The devices are closing: nothing they deliver is taken any more, also while their stop hangs.
        let before = bridge.count
        micSink(buffer())
        micSink(buffer())
        #expect(bridge.count == before, "\(how): the microphone was still listened to while its stop hung")
        audioBehaviour.release()
        cameraBehaviour.release()
        await until { log.count("audio stop end") == 1 && log.count("camera stop end") == 1 }
        #expect(log.count("audio stop end") == 1 && log.count("camera stop end") == 1, "\(how): a device was not closed")
        _ = rig
    }

    /// A plain `Phone`'s media controller shares the runners: its stop does not freeze the main actor either.
    @Test func aPlainPhonesStopDoesNotFreezeTheMainActorWhileADeviceHangs() async throws {
        try #require(DeviceHooks.guardIsOn)
        let log = Log(), audioBehaviour = Behaviour(), cameraBehaviour = Behaviour()
        let audio = FakeMic(log, audioBehaviour), camera = FakeLens(log, cameraBehaviour)
        audioBehaviour.set(.hang)
        cameraBehaviour.set(.hang)
        let core = CountingCore()
        let phone = Phone(
            core: core, media: .automatic,
            drivers: MediaDrivers(audio: { audio }, camera: { camera }))
        core.inner.send(.call(.created, .fake(id: 1, direction: .incoming, state: .active, video: true)))
        await until { log.count("audio start") == 1 && log.count("camera start") == 1 }
        await until { core.audio >= 0 }
        try await Task.sleep(for: .milliseconds(50))
        let micSink = try #require(audio.sink), pictureSink = try #require(camera.sink)
        await until {  // (what comes before the starts have returned is dropped)
            if core.audio == 0 { micSink(buffer()) }
            if core.video == 0 { pictureSink(picture(), 0) }
            return core.audio == 1 && core.video == 1
        }
        try #require(core.audio == 1 && core.video == 1, "the running devices were not listened to")
        let watchdog = Watchdog(seconds: 15) { audioBehaviour.release(); cameraBehaviour.release() }
        await phone.stop()
        watchdog.finish()
        #expect(!watchdog.fired, "the main actor was frozen by a device that hangs in stop()")
        micSink(buffer())
        pictureSink(picture(), 0)
        #expect(core.audio == 1 && core.video == 1, "a hanging device was still listened to after its closing began")
        audioBehaviour.release()
        cameraBehaviour.release()
    }

    /// A slow stop (5 s) is not waited for either.
    @Test func aSlowDeviceStopIsNotWaitedFor() async throws {
        try #require(DeviceHooks.guardIsOn)
        let r = try Rig()
        r.audioBehaviour.set(.slow)
        r.cameraBehaviour.set(.slow)
        await r.activate()
        await r.accounts.remove(r.account)
        #expect(
            r.log.count("audio stop end") == 0 && r.log.count("camera stop end") == 0, "remove waited for a slow device")
        await until({ r.log.count("audio stop end") == 1 && r.log.count("camera stop end") == 1 }, tries: 2000)
        #expect(
            r.log.count("audio stop end") == 1 && r.log.count("camera stop end") == 1, "a slow device was not closed")
    }

    /// The same device is started again only after its close has finished, however long that takes.
    @Test func aLaterStartOfTheSameDeviceWaitsForItsClose() async throws {
        try #require(DeviceHooks.guardIsOn)
        let r = try Rig()
        r.audioBehaviour.set(.hang)
        r.cameraBehaviour.set(.hang)
        await r.activate(id: 1)
        let (hangA, hangC) = (r.audioBehaviour, r.cameraBehaviour)
        let watchdog = Watchdog(seconds: 15) { hangA.release(); hangC.release() }  // only a frozen main actor needs it
        r.core.send(.call(.ended, .fake(id: 1, direction: .incoming, state: .ended, end: .remoteHangup)))
        await until { r.phone.calls.isEmpty }
        r.core.send(.call(.created, .fake(id: 2, direction: .incoming, state: .active, video: true)))  // a new call: start again
        await until { r.phone.calls.first?.id == 2 }
        try await Task.sleep(for: .milliseconds(300))
        watchdog.finish()
        #expect(!watchdog.fired, "the main actor was frozen by a device that hangs in stop()")
        #expect(r.log.count("audio start") == 1 && r.log.count("camera start") == 1, "a device was started while its close hung")
        r.releaseAll()
        await until { r.log.count("audio start") == 2 && r.log.count("camera start") == 2 }
        let audio = r.log.all.filter { $0.hasPrefix("audio") }
        #expect(audio == ["audio start", "audio stop begin", "audio stop end", "audio start"], "\(audio)")
        let camera = r.log.all.filter { $0.hasPrefix("camera") }
        #expect(camera == ["camera start", "camera stop begin", "camera stop end", "camera start"], "\(camera)")
    }

    /// A start that is refused tells nothing to the main actor and leaves the call up; the next start works.
    @Test func aRefusedStartLeavesNoDeviceOpenAndALaterStartWorks() async throws {
        try #require(DeviceHooks.guardIsOn)
        let r = try Rig()
        r.audioBehaviour.refuseStarts(2)  // the microphone, then the speaker alone: both refused
        r.cameraBehaviour.refuseStarts(1)
        await r.activate()
        try await Task.sleep(for: .milliseconds(150))
        #expect(r.log.count("audio stop begin") == 0 && r.log.count("camera stop begin") == 0, "a refused device was stopped")
        r.core.send(.call(.ended, .fake(id: 1, direction: .incoming, state: .ended, end: .remoteHangup)))
        await until { r.phone.calls.isEmpty }
        r.core.send(.call(.created, .fake(id: 2, direction: .incoming, state: .active, video: true)))
        await until { r.log.count("audio start") >= 3 && r.log.count("camera start") >= 2 }
        #expect(r.log.count("audio start") >= 3 && r.log.count("camera start") >= 2, "the devices did not start again")
        _ = await r.accounts.stop()
    }
}
