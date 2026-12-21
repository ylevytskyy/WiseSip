import AVFoundation
import CoreVideo
import Foundation
import Testing

@testable import WiseSip

/// A plain `Phone` (not one of an `Accounts`) that is dropped without `stop`: its devices close, its `incomingCalls` ends
/// and its core is freed and stopped, unless the app keeps a `Call` of it. The fake devices keep the sink of their run, as
/// the real ones do, and open nothing.
private final class Device: AudioDriving, CameraDriving, @unchecked Sendable {
    private let lock = NSLock()
    private var counts = (starts: 0, stops: 0)
    private var sound: MicrophoneSink?
    private var frame: FrameSink?
    private var positionHeld = false, positions = 0, stoppedOnMain = false
    var starts: Int { lock.withLock { counts.starts } }
    var stops: Int { lock.withLock { counts.stops } }
    var wasStoppedOnMain: Bool { lock.withLock { stoppedOnMain } }
    var positionsAsked: Int { lock.withLock { positions } }
    func holdPosition(_ on: Bool) { lock.withLock { positionHeld = on } }
    var session: AVCaptureSession? { nil }
    func start(microphone: Bool, into sink: @escaping MicrophoneSink) async throws {
        lock.withLock { (sound, counts.starts) = (sink, counts.starts + 1) }
    }
    func start(into sink: @escaping FrameSink) async throws {
        lock.withLock { (frame, counts.starts) = (sink, counts.starts + 1) }
    }
    func stop() {
        let main = Thread.isMainThread
        lock.withLock {
            counts.stops += 1
            if main { stoppedOnMain = true }
        }
    }
    func play(_ samples: [Int16]) {}
    func setPosition(_ position: CameraPosition) async throws {
        lock.withLock { positions += 1 }
        while lock.withLock({ positionHeld }) { try? await Task.sleep(for: .milliseconds(2)) }
    }

    /// The running capture delivers one buffer, or one picture.
    func deliver() {
        let (sound, frame) = lock.withLock { (self.sound, self.frame) }
        if let sound {
            let format = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 48000, channels: 1, interleaved: true)!
            let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 960)!
            buffer.frameLength = 960
            sound(buffer)
        }
        if let frame {
            var picture: CVPixelBuffer?
            CVPixelBufferCreate(nil, 16, 16, kCVPixelFormatType_32BGRA, nil, &picture)
            frame(picture!, 0)
        }
    }
}

private final class Box<Value>: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: Value
    init(_ value: Value) { stored = value }
    var value: Value {
        get { lock.withLock { stored } }
        set { lock.withLock { stored = newValue } }
    }
}

private final class WeakPhone: @unchecked Sendable { weak var value: Phone? }

/// A core that counts what it is given.
private final class CountingCore: CoreBridging, @unchecked Sendable {
    let inner = FakeCore(phoneKey: 101), taken = Box(0)
    var events: AsyncStream<CoreEvent> { inner.events }
    var inputs: AsyncStream<CoreInput> { inner.inputs }
    var onAudio: CoreAudioHandler?
    var onVideo: CoreVideoHandler?
    func dial(_ target: String, video: Bool) throws(PhoneError) -> UInt64 { try inner.dial(target, video: video) }
    func answer(call: UInt64, video: Bool) throws(PhoneError) {}
    func decline(call: UInt64) throws(PhoneError) {}
    func hangUp(call: UInt64) throws(PhoneError) {}
    func hold(call: UInt64) throws(PhoneError) {}
    func resume(call: UInt64) throws(PhoneError) {}
    func sendDTMF(call: UInt64, digits: String) throws(PhoneError) {}
    func setMuted(_ muted: Bool) throws(PhoneError) {}
    func setCameraEnabled(_ enabled: Bool) throws(PhoneError) {}
    func setInputs(audio: CoreAudioInput, video: CoreVideoInput) {}
    func pushAudio(_ buffer: AVAudioPCMBuffer) throws(PhoneError) { taken.value += 1 }
    func pushVideo(_ pixelBuffer: CVPixelBuffer, rotation: Int) throws(PhoneError) { taken.value += 1 }
    func stats(call: UInt64) async -> CallStats? { nil }
    func stop() async { await inner.stop() }
}

/// Empties `box` on a thread of its own and returns when that is done, without a turn of the main actor.
private func emptyOnAnotherThread(_ box: Box<Phone?>) {
    let done = DispatchSemaphore(value: 0)
    Thread {
        box.value = nil
        done.signal()
    }.start()
    _ = done.wait(timeout: .now() + 3)
}

@MainActor private func until(_ condition: @MainActor () -> Bool, tries: Int = 1000) async {
    for _ in 0..<tries where !condition() { try? await Task.sleep(for: .milliseconds(10)) }
}

@MainActor private func isRegistered(_ phone: Phone) -> Bool {
    if case .registered = phone.registration { true } else { false }
}

@MainActor @Suite(.serialized) struct PhoneDropTests {
    private func account(_ user: String, _ server: TestServer) -> Phone.Account {
        Phone.Account(user: user, password: server.users[0].password, domain: server.host, port: server.port)
    }

    private func made(
        _ account: Phone.Account, _ media: MediaOptions, _ audio: Device, _ camera: Device
    ) throws -> (Phone, CoreBridge) {
        let core = try CoreBridge(
            config: CoreConfig(
                user: account.user, password: account.password, domain: account.domain, port: account.port))
        // An address that an earlier test's phone had is free to be given again: forget what was recorded for it.
        BackgroundStop.forget(core.phoneKey)
        return (Phone(core: core, media: media, drivers: MediaDrivers(audio: { audio }, camera: { camera }), account: account), core)
    }

    /// The real Core: nothing is left of a dropped phone, in every media mode, with and without a call; the far end's call
    /// ends.
    @Test(.enabled(if: TestServer.current != nil), arguments: [MediaOptions.custom, .synthetic, .automatic], [false, true])
    func aDroppedPhoneFreesItsCoreAndClosesItsDevices(media: MediaOptions, callUp: Bool) async throws {
        try #require(DeviceHooks.guardIsOn)
        let server = try #require(TestServer.current), audio = Device(), camera = Device()
        let far = try Phone(account: account("2552", server), media: .custom)
        await until { isRegistered(far) }
        weak var weakPhone: Phone?
        weak var weakCore: CoreBridge?
        var key: UInt = 0
        func scope() async throws {
            let (phone, core) = try made(account("2551", server), media, audio, camera)
            (weakPhone, weakCore, key) = (phone, core, core.phoneKey)
            await until { isRegistered(phone) }
            try #require(isRegistered(phone))
            guard callUp else { return }
            let call = try phone.startCall(to: "2552", video: true)
            await until { far.incomingCall != nil }
            try far.incomingCall?.answer(video: true)
            await until { call.state == .active && far.activeCall?.state == .active }
            try #require(call.state == .active)
            await until { (media == .custom || audio.starts == 1) && (media != .automatic || camera.starts == 1) }
            try await Task.sleep(for: .milliseconds(100))
        }
        try await scope()
        await until { weakPhone == nil && weakCore == nil && BackgroundStop.hasFinished(key) }
        #expect(weakPhone == nil, "\(media), call \(callUp): something keeps the phone")
        #expect(weakCore == nil, "\(media), call \(callUp): something keeps the core")
        #expect(BackgroundStop.hasFinished(key), "\(media), call \(callUp): the native phone still runs")
        await until({ far.calls.isEmpty && audio.stops == audio.starts && camera.stops == camera.starts }, tries: 300)
        #expect(audio.stops == audio.starts && camera.stops == camera.starts, "a device is still on")
        #expect(audio.starts == (callUp && media != .custom ? 1 : 0) && camera.starts == (callUp && media == .automatic ? 1 : 0))
        #expect(far.calls.isEmpty, "the far end is still in the call")
        let phoneOfThisTest = weakCore
        await phoneOfThisTest?.stop()
        await far.stop()
    }

    /// What the app may keep of a dropped phone: `incomingCalls` ends, and keeps nothing; a `Call` keeps the native phone
    /// (and its call) until the app lets it go, but no device; so does a ringing call that nobody has read from a kept
    /// `incomingCalls`.
    @Test(.enabled(if: TestServer.current != nil), arguments: ["stream", "call", "unread call"])
    func whatTheAppKeepsOfADroppedPhone(keep: String) async throws {
        try #require(DeviceHooks.guardIsOn)
        let server = try #require(TestServer.current), audio = Device(), camera = Device()
        let far = try Phone(account: account("2554", server), media: .custom)
        await until { isRegistered(far) }
        weak var weakPhone: Phone?
        var key: UInt = 0, call: Call?, stream: AsyncStream<Call>?
        func scope() async throws {
            let (phone, core) = try made(account("2553", server), .automatic, audio, camera)
            (weakPhone, key) = (phone, core.phoneKey)
            await until { isRegistered(phone) }
            if keep == "unread call" {
                _ = try far.startCall(to: "2553", video: false)
                await until { phone.incomingCall != nil }
                try #require(phone.incomingCall != nil)
            } else {
                let made = try phone.startCall(to: "2554", video: true)
                await until { far.incomingCall != nil }
                try far.incomingCall?.answer(video: true)
                await until { made.state == .active && audio.starts == 1 && camera.starts == 1 }
                try #require(audio.starts == 1 && camera.starts == 1)
                try await Task.sleep(for: .milliseconds(100))
                if keep == "call" { call = made }
            }
            if keep != "call" { stream = phone.incomingCalls }
        }
        try await scope()
        await until({ weakPhone == nil && audio.stops == audio.starts && camera.stops == camera.starts }, tries: 300)
        #expect(weakPhone == nil, "keep \(keep): something keeps the phone")
        #expect(audio.stops == audio.starts && camera.stops == camera.starts, "keep \(keep): a device is still on")
        if keep == "stream" {
            await until { BackgroundStop.hasFinished(key) }
            #expect(BackgroundStop.hasFinished(key), "the stream keeps the native phone")
        } else {
            try await Task.sleep(for: .seconds(1))
            #expect(!BackgroundStop.hasFinished(key), "the native phone was stopped under the app's call")
        }
        if let kept = stream {
            let ended = Box(false), read = Box(0)
            let reader = Task { @MainActor in
                for await _ in kept { read.value += 1 }
                ended.value = true
            }
            stream = nil
            await until({ ended.value }, tries: 300)
            #expect(ended.value, "incomingCalls did not end with its phone")
            #expect(read.value == (keep == "unread call" ? 1 : 0))
            reader.cancel()
        }
        withExtendedLifetime(call) {}
        call = nil
        await until { BackgroundStop.hasFinished(key) }
        #expect(BackgroundStop.hasFinished(key), "keep \(keep): the native phone still runs after everything was let go")
        await far.stop()
    }

    /// The last reference is released inside the app's `onAudio`, on a media thread of the Core: the devices close and the
    /// native phone stops, neither of them there.
    @Test(.enabled(if: TestServer.current != nil))
    func theLastReferenceReleasedInsideOnAudioClosesTheDevicesAndStopsTheNativePhone() async throws {
        try #require(DeviceHooks.guardIsOn)
        let server = try #require(TestServer.current), audio = Device(), camera = Device()
        let far = try Phone(account: account("2556", server), media: .custom, toneHz: 1000)
        await until { isRegistered(far) }
        let box = WeakPhone(), entered = Box(false), go = Box(false), left = Box(false)
        var key: UInt = 0
        func scope() async throws {
            let (phone, core) = try made(account("2555", server), .automatic, audio, camera)
            (box.value, key) = (phone, core.phoneKey)
            phone.onAudio = { _ in
                guard !entered.value, let strong = box.value else { return }
                withExtendedLifetime(strong) {
                    entered.value = true
                    for _ in 0..<600 where !go.value { usleep(5000) }
                }
                left.value = true
            }
            await until { isRegistered(phone) }
            let call = try phone.startCall(to: "2556", video: true)
            await until { far.incomingCall != nil }
            try far.incomingCall?.answer(video: true)
            await until { call.state == .active && audio.starts == 1 && camera.starts == 1 && entered.value }
            try #require(entered.value, "the phone gave no audio")
        }
        try await scope()
        try await Task.sleep(for: .milliseconds(300))
        #expect(box.value != nil && audio.stops == 0, "the callback does not hold the last reference")
        go.value = true
        await until { BackgroundStop.hasFinished(key) && audio.stops == 1 && camera.stops == 1 }
        #expect(left.value && box.value == nil)
        #expect(audio.stops == 1 && camera.stops == 1, "a device is still on")
        #expect(BackgroundStop.hasFinished(key), "the native phone still runs")
        await far.stop()
    }

    private func droppable(_ audio: Device, _ camera: Device, _ core: CountingCore) async throws -> Phone {
        let phone = Phone(core: core, media: .automatic, drivers: MediaDrivers(audio: { audio }, camera: { camera }))
        core.inner.send(.call(.created, .fake(id: 1, direction: .incoming, state: .active, video: true)))
        await until {
            if core.taken.value < 2 {
                audio.deliver()
                camera.deliver()
            }
            return core.taken.value >= 2
        }
        try #require(core.taken.value >= 2, "the devices do not run")
        try await Task.sleep(for: .milliseconds(50))
        return phone
    }

    /// The same for an `Accounts`, whose phone the app keeps (so that the core takes what it is given).
    @Test func nothingIsTakenFromTheMomentAnAccountsIsDropped() async throws {
        try #require(DeviceHooks.guardIsOn)
        final class Bridge: BridgeBridging, @unchecked Sendable {
            let taken = Box(0)
            var onAudio: BridgeAudioHandler?
            var onMode: BridgeModeHandler?
            func pushAudio(_ buffer: AVAudioPCMBuffer) throws(PhoneError) { taken.value += 1 }
            func focus(_ phone: any CoreBridging, call: UInt64) throws(PhoneError) {}
            func hold(_ phone: any CoreBridging, call: UInt64) throws(PhoneError) {}
            func split(_ phone: any CoreBridging, call: UInt64) throws(PhoneError) {}
            func merge(_ phones: [any CoreBridging], calls: [UInt64]) throws(PhoneError) {}
            func stop() async throws(PhoneError) {}
        }
        let audio = Device(), camera = Device(), core = CountingCore(), bridge = Bridge()
        var accounts: Accounts? = Accounts(
            bridge: bridge, media: .automatic, drivers: MediaDrivers(audio: { audio }, camera: { camera })
        ) { _ throws(PhoneError) in core }
        let phone = try accounts!.add(Phone.Account(user: "A", password: "x", domain: "pbx.test"))
        core.inner.send(.call(.created, .fake(id: 1, direction: .incoming, state: .active, video: true)))
        await until {
            if bridge.taken.value == 0 { audio.deliver() }
            if core.taken.value == 0 { camera.deliver() }
            return bridge.taken.value > 0 && core.taken.value > 0
        }
        try await Task.sleep(for: .milliseconds(50))
        let (sounds, pictures) = (bridge.taken.value, core.taken.value)
        try #require(sounds > 0 && pictures > 0)
        weak let weakAccounts = accounts
        accounts = nil
        try #require(weakAccounts == nil)
        audio.deliver()
        camera.deliver()
        #expect(bridge.taken.value == sounds && core.taken.value == pictures, "taken after the drop")
        await until { audio.stops == 1 && camera.stops == 1 }
        #expect(audio.stops == 1 && camera.stops == 1)
        withExtendedLifetime(phone) {}
    }

    /// From the moment of the drop nothing is taken, also when the core lives on (the app keeps a call) and the main actor
    /// is busy; the devices are stopped off the main actor.
    @Test(arguments: [true, false])
    func nothingIsTakenFromTheMomentOfTheDrop(onTheMainActor: Bool) async throws {
        try #require(DeviceHooks.guardIsOn)
        let audio = Device(), camera = Device(), core = CountingCore()
        var phone: Phone? = try await droppable(audio, camera, core)
        weak let weakPhone = phone
        let before = core.taken.value
        if onTheMainActor {
            phone = nil
        } else {
            let last = Box(phone)
            phone = nil
            emptyOnAnotherThread(last)
        }
        // Nothing on the main actor has run since.
        try #require(weakPhone == nil)
        audio.deliver()
        camera.deliver()
        #expect(core.taken.value == before, "taken after the drop")
        await until { audio.stops == 1 && camera.stops == 1 }
        #expect(audio.stops == 1 && camera.stops == 1, "a device is still on")
        #expect(!audio.wasStoppedOnMain && !camera.wasStoppedOnMain)
        audio.deliver()
        camera.deliver()
        #expect(core.taken.value == before)
    }

    /// A camera that hangs while its position is set keeps the media controller, but no device on.
    @Test func aPhoneDroppedWhileTheCameraSetsItsPositionLeavesNoDeviceOn() async throws {
        try #require(DeviceHooks.guardIsOn)
        let audio = Device(), camera = Device(), core = CountingCore()
        camera.holdPosition(true)
        var phone: Phone? = try await droppable(audio, camera, core)
        phone?.cameraPosition = .back
        await until { camera.positionsAsked == 1 }
        try #require(camera.positionsAsked == 1)
        weak let weakPhone = phone
        phone = nil
        #expect(weakPhone == nil)
        await until({ audio.stops == 1 && camera.stops == 1 }, tries: 100)
        #expect(audio.stops == 1 && camera.stops == 1, "a device is still on")
        camera.holdPosition(false)
    }

    /// A runner that goes while its device runs closes it (the controllers stop their runners first; this is the last
    /// resort, so that no device is ever left on), and gives its run back.
    @Test func aRunnerThatGoesWhileItsDeviceRunsClosesIt() async throws {
        let device = Device(), gate = DeviceGate(), idle = Box(false)
        func scope() async {
            let runner = MediaController.Runner(
                gate: gate, start: { true }, stop: { device.stop() }, started: {}, stopped: {})
            runner.want(true)
            await until { runner.isRunning }
            runner.executor.whenIdle { idle.value = true }
            #expect(!idle.value && gate.isOpen)
        }
        await scope()
        await until({ device.stops == 1 && idle.value }, tries: 100)
        #expect(device.stops == 1 && idle.value && !gate.isOpen)
    }
}
