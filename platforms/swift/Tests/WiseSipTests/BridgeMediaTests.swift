import AVFoundation
import Foundation
import Testing

@testable import WiseSip

/// A Bridge that records what the microphone pushes and lets a test play audio out of it.
private final class RecordingBridge: BridgeBridging, @unchecked Sendable {
    private let lock = NSLock()
    private var pushed: [Int] = []
    private var audioHandler: BridgeAudioHandler?
    var pushedFrames: [Int] { lock.withLock { pushed } }

    var onAudio: BridgeAudioHandler? {
        get { lock.withLock { audioHandler } }
        set { lock.withLock { audioHandler = newValue } }
    }
    var onMode: BridgeModeHandler?
    func send(mode: LegMode, for phone: UInt) { onMode?(phone, mode) }

    func pushAudio(_ buffer: AVAudioPCMBuffer) throws(PhoneError) {
        lock.withLock { pushed.append(Int(buffer.frameLength)) }
    }
    func focus(_ phone: any CoreBridging, call: UInt64) throws(PhoneError) {}
    func hold(_ phone: any CoreBridging, call: UInt64) throws(PhoneError) {}
    func split(_ phone: any CoreBridging, call: UInt64) throws(PhoneError) {}
    func merge(_ phones: [any CoreBridging], calls: [UInt64]) throws(PhoneError) {}
    func stop() async throws(PhoneError) {}
}

/// An audio device that counts its starts and stops, keeps the microphone's sink and the samples it plays.
private final class DeviceAudio: AudioDriving, @unchecked Sendable {
    private let lock = NSLock()
    private var microphones: [Bool] = []
    private var stopCount = 0
    private var played: [[Int16]] = []
    private var denied = false
    private var held = false
    private var sink: MicrophoneSink?
    var onMicrophone: MicrophoneSink? { lock.withLock { sink } }

    var starts: [Bool] { lock.withLock { microphones } }
    var stops: Int { lock.withLock { stopCount } }
    var plays: [[Int16]] { lock.withLock { played } }
    func denyMicrophone() { lock.withLock { denied = true } }
    /// A start that is accepted counts itself and then does not return until `release`.
    func hold() { lock.withLock { held = true } }
    func release() { lock.withLock { held = false } }

    func start(microphone: Bool, into sink: @escaping MicrophoneSink) async throws {
        let refuse = lock.withLock { () -> Bool in
            let refuse = denied && microphone
            self.sink = sink
            if !refuse { microphones.append(microphone) }
            return refuse
        }
        if refuse { throw AudioIOError.microphoneAccessDenied }
        while lock.withLock({ held }) { try await Task.sleep(for: .milliseconds(2)) }
    }
    func stop() { lock.withLock { stopCount += 1 } }
    func play(_ samples: [Int16]) { lock.withLock { played.append(samples) } }
}

private final class DeviceCamera: CameraDriving, @unchecked Sendable {
    private let lock = NSLock()
    private var startCount = 0
    private var stopCount = 0
    private var sink: FrameSink?
    private var held = false
    var starts: Int { lock.withLock { startCount } }
    var stops: Int { lock.withLock { stopCount } }
    /// A start counts itself at once and then does not return until `release`.
    func hold() { lock.withLock { held = true } }
    func release() { lock.withLock { held = false } }
    var onFrame: FrameSink? { lock.withLock { sink } }
    private let preview = AVCaptureSession()
    private var showsPreview = false
    /// The capture session this camera shows (nil unless a test asks for one; nothing is attached to it).
    func showPreview() { lock.withLock { showsPreview = true } }
    var session: AVCaptureSession? { lock.withLock { showsPreview ? preview : nil } }
    func start(into sink: @escaping FrameSink) async throws {
        lock.withLock {
            self.sink = sink
            startCount += 1
        }
        while lock.withLock({ held }) { try await Task.sleep(for: .milliseconds(2)) }
    }
    func stop() { lock.withLock { stopCount += 1 } }
    func setPosition(_ position: CameraPosition) async throws {}
}

/// The pictures a FakeCore was given by `pushVideo` (the fake itself takes none), by rotation.
private let pushedPictures = PushedPictures()
private final class PushedPictures: @unchecked Sendable {
    private let lock = NSLock()
    private var byCore: [ObjectIdentifier: [Int]] = [:]
    func add(_ core: FakeCore, rotation: Int) { lock.withLock { byCore[ObjectIdentifier(core), default: []].append(rotation) } }
    /// A new core may have the address of one that is gone, whose pictures are not its own.
    func forget(_ core: FakeCore) { lock.withLock { byCore[ObjectIdentifier(core)] = nil } }
    func rotations(_ core: FakeCore) -> [Int] { lock.withLock { byCore[ObjectIdentifier(core)] ?? [] } }
}

extension FakeCore {
    func pushVideo(_ pixelBuffer: CVPixelBuffer, rotation: Int) throws(PhoneError) {
        pushedPictures.add(self, rotation: rotation)
    }
}

private func picture() -> CVPixelBuffer {
    var buffer: CVPixelBuffer?
    CVPixelBufferCreate(nil, 16, 16, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, nil, &buffer)
    return buffer!
}

@MainActor private func settle(_ until: @MainActor () -> Bool) async {
    for _ in 0..<3000 {
        if until() { return }
        try? await Task.sleep(for: .milliseconds(5))
    }
}

private func mono48k(_ frames: Int) -> AVAudioPCMBuffer {
    let format = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 48000, channels: 1, interleaved: true)!
    let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(frames))!
    buffer.frameLength = AVAudioFrameCount(frames)
    return buffer
}

#if os(iOS)
private final class DeviceSession: AudioSessioning, @unchecked Sendable {
    private let lock = NSLock()
    private var activations: [Bool] = []
    var activeCalls: [Bool] { lock.withLock { activations } }
    func configure(
        category: AVAudioSession.Category, mode: AVAudioSession.Mode, options: AVAudioSession.CategoryOptions
    ) throws {}
    func setActive(_ active: Bool, options: AVAudioSession.SetActiveOptions) throws {
        lock.withLock { activations.append(active) }
    }
    func overrideSpeaker(_ on: Bool) throws {}
}
#endif

@MainActor private struct Rig {
    let accounts: Accounts
    let bridge = RecordingBridge()
    let device = DeviceAudio()
    let camera = DeviceCamera()
    let coreA = FakeCore(phoneKey: 201)
    let coreB = FakeCore(phoneKey: 202)
    let phoneA: Phone
    let phoneB: Phone
    #if os(iOS)
    let session = DeviceSession()
    #endif

    init(mode: MediaOptions = .automatic) throws {
        [coreA, coreB].forEach(pushedPictures.forget)
        let (device, camera, cores) = (device, camera, ["1111": coreA, "1112": coreB])
        #if os(iOS)
        let session = session
        let drivers = MediaDrivers(
            audio: { device }, camera: { camera }, session: SessionOwner(session), notifications: NotificationCenter())
        #else
        let drivers = MediaDrivers(audio: { device }, camera: { camera })
        #endif
        accounts = Accounts(bridge: bridge, media: mode, drivers: drivers) { account throws(PhoneError) in
            guard let core = cores[account.user] else { throw .invalidArgument }
            return core
        }
        phoneA = try accounts.add(Phone.Account(user: "1111", password: "x", domain: "pbx.test"))
        phoneB = try accounts.add(Phone.Account(user: "1112", password: "x", domain: "pbx.test"))
    }

    func activate(_ core: FakeCore, _ phone: Phone, id: UInt64 = 1) async {
        core.send(.call(.created, .fake(id: id, direction: .incoming, state: .active)))
        await settle { phone.calls.contains { $0.id == id } }
    }

    func end(_ core: FakeCore, _ phone: Phone, id: UInt64 = 1) async {
        core.send(.call(.ended, .fake(id: id, direction: .incoming, state: .ended, end: .remoteHangup)))
        await settle { !phone.calls.contains { $0.id == id } }
    }
}

@MainActor @Suite struct BridgeMediaTests {
    @Test func theDeviceStartsOnceWithTheMicrophoneForTwoAccountsAndStopsWithTheLastCall() async throws {
        let rig = try Rig()
        await rig.activate(rig.coreA, rig.phoneA)
        await settle { rig.device.starts.count == 1 }
        #expect(rig.device.starts == [true])

        await rig.activate(rig.coreB, rig.phoneB)
        try await Task.sleep(for: .milliseconds(100))
        #expect(rig.device.starts == [true], "the second call does not restart the device")
        #expect(rig.device.stops == 0)

        await rig.end(rig.coreA, rig.phoneA)
        try await Task.sleep(for: .milliseconds(100))
        #expect(rig.device.stops == 0, "one call is still active")

        await rig.end(rig.coreB, rig.phoneB)
        await settle { rig.device.stops == 1 }
        try await Task.sleep(for: .milliseconds(100))
        #expect(rig.device.stops == 1)
        #expect(rig.device.starts == [true])
    }

    @Test func microphoneBuffersReachTheBridgeAndTheBridgesAudioReachesTheSpeakerAndOnAudio() async throws {
        let rig = try Rig()
        await rig.activate(rig.coreA, rig.phoneA)
        await settle { rig.device.starts.count == 1 }

        let sink = try #require(rig.device.onMicrophone)
        await settle {  // (what comes before the start has returned is dropped)
            if !(rig.bridge.pushedFrames == [480]) { sink(mono48k(480)) }
            return rig.bridge.pushedFrames == [480]
        }
        #expect(rig.bridge.pushedFrames == [480])

        let heard = Heard()
        rig.accounts.onAudio = { heard.add($0) }
        let samples = [Int16](repeating: 7, count: 960)
        let deliver = try #require(rig.bridge.onAudio)
        deliver(samples, 48000)
        #expect(rig.device.plays == [samples])
        #expect(heard.frames == [960])
        #expect(heard.rate == 48000)
    }

    @Test func aDeniedMicrophoneLeavesTheSpeakerRunning() async throws {
        let rig = try Rig()
        rig.device.denyMicrophone()
        await rig.activate(rig.coreA, rig.phoneA)
        await settle { rig.device.starts.count == 1 }
        #expect(rig.device.starts == [false])

        let samples = [Int16](repeating: 3, count: 960)
        let deliver = try #require(rig.bridge.onAudio)
        deliver(samples, 48000)
        #expect(rig.device.plays == [samples])
    }

    @Test func theBridgesAudioReachesTheSpeakerWhileTheDeviceIsStillStarting() async throws {
        let rig = try Rig()
        rig.device.hold()
        await rig.activate(rig.coreA, rig.phoneA)
        await settle { rig.device.starts.count == 1 }

        let samples = [Int16](repeating: 5, count: 960)
        let deliver = try #require(rig.bridge.onAudio)
        deliver(samples, 48000)
        rig.device.release()
        #expect(rig.device.plays == [samples])
    }

    @Test func aSyntheticAccountsGivesEveryAddedPhoneTheFeedAndTheSyntheticCameraOnce() async throws {
        let rig = try Rig(mode: .synthetic)
        let inputs = FakeCore.Command.setInputs(.feed, .synthetic)
        #expect(rig.coreA.commands.filter { $0 == inputs }.count == 1)
        #expect(rig.coreB.commands.filter { $0 == inputs }.count == 1)
        #expect(rig.coreA.commands.count == 1 && rig.coreB.commands.count == 1)
    }

    @Test func oneCameraRunsWhileACallHasVideoAndItsPicturesGoToThePhonesWithAnActiveVideoCall() async throws {
        let rig = try Rig()
        await rig.activate(rig.coreA, rig.phoneA)
        await rig.activate(rig.coreB, rig.phoneB)
        await settle { rig.camera.starts == 1 }
        try await Task.sleep(for: .milliseconds(100))
        #expect(rig.camera.starts == 1, "one camera for two calls")
        #expect(rig.accounts.cameraSession == nil, "the fake camera has no session")

        let frame = try #require(rig.camera.onFrame)
        await settle {  // (what comes before the start has returned is dropped)
            if !(pushedPictures.rotations(rig.coreB) == [90]) { frame(picture(), 90) }
            return pushedPictures.rotations(rig.coreB) == [90]
        }
        #expect(pushedPictures.rotations(rig.coreA) == [90])
        #expect(pushedPictures.rotations(rig.coreB) == [90])

        await rig.end(rig.coreA, rig.phoneA)
        try await Task.sleep(for: .milliseconds(100))
        #expect(rig.camera.stops == 0, "one video call is still active")
        frame(picture(), 0)
        #expect(pushedPictures.rotations(rig.coreA) == [90], "an ended call's phone got a picture")
        #expect(pushedPictures.rotations(rig.coreB) == [90, 0])

        await rig.end(rig.coreB, rig.phoneB)
        await settle { rig.camera.stops == 1 }
        try await Task.sleep(for: .milliseconds(100))
        #expect(rig.camera.stops == 1)
        #expect(rig.camera.starts == 1)
    }

    /// R14 and R15: the shared camera's pictures go only to phones with an active video call whose camera is on and that
    /// is not held; to no other phone, so that no picture waits in a slot for the phone's next call.
    @Test(arguments: ["idle", "audio only", "ringing video", "camera off", "held"])
    func aPhoneThatIsNotInAnActiveVideoCallGetsNoPicture(state: String) async throws {
        let rig = try Rig()
        await rig.activate(rig.coreA, rig.phoneA)  // A keeps the camera running with a video call
        switch state {
        case "idle": break
        case "audio only":
            rig.coreB.send(.call(.created, .fake(id: 1, direction: .incoming, state: .active, video: false)))
        case "ringing video":
            rig.coreB.send(.call(.created, .fake(id: 1, direction: .incoming, state: .incoming, video: true)))
        case "camera off":
            await rig.activate(rig.coreB, rig.phoneB)
            rig.phoneB.isCameraEnabled = false
        default:
            await rig.activate(rig.coreB, rig.phoneB)
            rig.bridge.send(mode: .held, for: 202)
            await settle { rig.phoneB.calls.first?.mode == .held }
        }
        await settle { rig.camera.starts == 1 }
        await settle { state == "idle" || !rig.phoneB.calls.isEmpty }
        let frame = try #require(rig.camera.onFrame)
        await settle {  // (what comes before the start has returned is dropped)
            if !(pushedPictures.rotations(rig.coreA) == [90]) { frame(picture(), 90) }
            return pushedPictures.rotations(rig.coreA) == [90]
        }
        #expect(pushedPictures.rotations(rig.coreA) == [90])
        #expect(pushedPictures.rotations(rig.coreB).isEmpty, "\(state): the phone got a picture")
    }

    /// No picture reaches a phone after the change that takes it out: the call's end, the camera switch, a hold, a remove
    /// and a stop; the check is made when the picture is pushed, on the camera's thread.
    @Test(arguments: ["switch off", "hold", "end", "remove", "stop"])
    func aPictureAfterTheChangeThatTakesAPhoneOutIsNotPushedToIt(change: String) async throws {
        let rig = try Rig()
        await rig.activate(rig.coreA, rig.phoneA)
        await rig.activate(rig.coreB, rig.phoneB)
        await settle { rig.camera.starts == 1 }
        let frame = try #require(rig.camera.onFrame)
        await settle {  // (what comes before the start has returned is dropped)
            if !(pushedPictures.rotations(rig.coreB) == [1]) { frame(picture(), 1) }
            return pushedPictures.rotations(rig.coreB) == [1]
        }
        #expect(pushedPictures.rotations(rig.coreB) == [1])
        switch change {
        case "switch off": rig.phoneB.isCameraEnabled = false
        case "hold":
            rig.bridge.send(mode: .held, for: 202)
            await settle { rig.phoneB.calls.first?.mode == .held }
        case "end": await rig.end(rig.coreB, rig.phoneB)
        case "remove": await rig.accounts.remove(Phone.Account(user: "1112", password: "x", domain: "pbx.test"))
        default: _ = await rig.accounts.stop()
        }
        frame(picture(), 2)
        #expect(pushedPictures.rotations(rig.coreB) == [1], "\(change): a picture reached the phone after it")
        if change != "stop" { #expect(pushedPictures.rotations(rig.coreA) == [1, 2]) }
    }

    /// The phone that starts a video call after others do gets the pictures from then on, and only those.
    @Test func aPhoneThatStartsAVideoCallGetsThePicturesFromThen() async throws {
        let rig = try Rig()
        await rig.activate(rig.coreA, rig.phoneA)
        await settle { rig.camera.starts == 1 }
        let frame = try #require(rig.camera.onFrame)
        await settle {  // (what comes before the start has returned is dropped)
            if !(pushedPictures.rotations(rig.coreA) == [5]) { frame(picture(), 5) }
            return pushedPictures.rotations(rig.coreA) == [5]
        }
        #expect(pushedPictures.rotations(rig.coreB).isEmpty)
        await rig.activate(rig.coreB, rig.phoneB)
        frame(picture(), 6)
        #expect(pushedPictures.rotations(rig.coreB) == [6], "only pictures from the call's start on")
    }

    /// A held call that becomes private or merged again gets the pictures again: the picture gate follows the mode, not
    /// only the hold.
    @Test(arguments: [LegMode.private, .merged])
    func aHeldCallThatBecomesPrivateOrMergedGetsThePicturesAgain(back: LegMode) async throws {
        let rig = try Rig()
        await rig.activate(rig.coreA, rig.phoneA)
        await rig.activate(rig.coreB, rig.phoneB)
        await settle { rig.camera.starts == 1 }
        let frame = try #require(rig.camera.onFrame)
        await settle {  // (what comes before the start has returned is dropped)
            if !(pushedPictures.rotations(rig.coreB) == [1]) { frame(picture(), 1) }
            return pushedPictures.rotations(rig.coreB) == [1]
        }
        #expect(pushedPictures.rotations(rig.coreB) == [1])
        rig.bridge.send(mode: .held, for: 202)
        await settle { rig.phoneB.calls.first?.mode == .held }
        frame(picture(), 2)
        #expect(pushedPictures.rotations(rig.coreB) == [1], "a held call got a picture")
        rig.bridge.send(mode: back, for: 202)
        await settle { rig.phoneB.calls.first?.mode == (back == .private ? .private : .merged) }
        frame(picture(), 3)
        #expect(pushedPictures.rotations(rig.coreB) == [1, 3], "\(back): the pictures did not start again")
    }

    // MARK: R14: the camera runs while an active call has video and its phone's camera is on

    @Test func theCameraRunsExactlyWhileSomeActiveVideoCallsPhoneHasItsCameraOn() async throws {
        let rig = try Rig()
        await rig.activate(rig.coreA, rig.phoneA)
        await rig.activate(rig.coreB, rig.phoneB)
        await settle { rig.camera.starts == 1 }

        rig.phoneA.isCameraEnabled = false
        try await Task.sleep(for: .milliseconds(100))
        #expect(rig.camera.stops == 0, "the other account's call still needs the camera")

        rig.phoneB.isCameraEnabled = false
        await settle { rig.camera.stops == 1 }
        try await Task.sleep(for: .milliseconds(100))
        #expect(rig.camera.stops == 1, "every camera is off, so the device is off")
        #expect(rig.camera.starts == 1)

        rig.phoneA.isCameraEnabled = true
        await settle { rig.camera.starts == 2 }
        try await Task.sleep(for: .milliseconds(100))
        #expect(rig.camera.starts == 2)
        #expect(rig.camera.stops == 1)
    }

    @Test func aCameraStartThatReturnsAfterTheSwitchOffLeavesTheDeviceOff() async throws {
        let rig = try Rig()
        rig.camera.hold()
        await rig.activate(rig.coreA, rig.phoneA)
        await settle { rig.camera.starts == 1 }
        rig.phoneA.isCameraEnabled = false
        rig.camera.release()
        await settle { rig.camera.stops == 1 }
        try await Task.sleep(for: .milliseconds(100))
        #expect(rig.camera.starts == 1)
        #expect(rig.camera.stops == 1, "the late start left the camera on")
    }

    /// Removing the last phone with video stops the camera and clears the session it showed, on the removed phone too.
    @Test func removingTheLastVideoPhoneClearsItsCameraSession() async throws {
        let rig = try Rig()
        rig.camera.showPreview()
        rig.coreA.send(.call(.created, .fake(id: 1, direction: .incoming, state: .active, video: true)))
        rig.coreB.send(.call(.created, .fake(id: 1, direction: .incoming, state: .active, video: false)))
        await settle { rig.phoneA.calls.count == 1 && rig.phoneB.calls.count == 1 }
        await settle { rig.accounts.cameraSession != nil }
        #expect(rig.accounts.cameraSession != nil)
        #expect(rig.phoneA.cameraSession != nil)

        await rig.accounts.remove(Phone.Account(user: "1111", password: "x", domain: "pbx.test"))
        #expect(rig.accounts.cameraSession == nil)
        #expect(rig.phoneA.cameraSession == nil, "the removed phone still shows a camera session")
    }

    @Test func aRingingVideoCallBesideAnActiveAudioCallDoesNotStartTheCamera() async throws {
        let rig = try Rig()
        rig.coreA.send(.call(.created, .fake(id: 1, direction: .incoming, state: .active, video: false)))
        rig.coreB.send(.call(.created, .fake(id: 1, direction: .incoming, state: .incoming, video: true)))
        await settle { rig.phoneA.calls.count == 1 && rig.phoneB.calls.count == 1 }
        await settle { rig.device.starts.count == 1 }
        try await Task.sleep(for: .milliseconds(150))
        #expect(rig.camera.starts == 0)
    }

    /// A single phone: its camera follows the newest active call, like the routing of R9.
    @Test func aSinglePhonesCameraFollowsItsNewestActiveCall() async throws {
        let core = FakeCore()
        let camera = DeviceCamera()
        let device = DeviceAudio()
        let phone = Phone(
            core: core, media: .automatic,
            drivers: MediaDrivers(audio: { device }, camera: { camera }))
        core.send(.call(.created, .fake(id: 1, direction: .incoming, state: .active, video: false)))
        core.send(.call(.created, .fake(id: 2, direction: .incoming, state: .active, video: true)))
        await settle { phone.calls.count == 2 }
        await settle { camera.starts == 1 }
        try await Task.sleep(for: .milliseconds(100))
        #expect(camera.starts == 1, "the newest active call has video")
        phone.isCameraEnabled = false
        await settle { camera.stops == 1 }
        #expect(camera.stops == 1)
        await phone.stop()
    }

    @Test func aCustomAccountsRunsNoCameraAndGivesNoInputs() async throws {
        let rig = try Rig(mode: .custom)
        await rig.activate(rig.coreA, rig.phoneA)
        try await Task.sleep(for: .milliseconds(100))
        #expect(rig.camera.starts == 0)
        #expect(rig.device.starts.isEmpty)
        #expect(rig.coreA.commands.isEmpty && rig.coreB.commands.isEmpty)
    }

    @Test func aSyntheticAccountsPlaysTheSpeakerOnly() async throws {
        let rig = try Rig(mode: .synthetic)
        await rig.activate(rig.coreA, rig.phoneA)
        await settle { rig.device.starts.count == 1 }
        #expect(rig.device.starts == [false])
    }

    #if os(iOS)
    @Test func twoCallsActivateTheAudioSessionOnce() async throws {
        let rig = try Rig()
        await rig.activate(rig.coreA, rig.phoneA)
        await rig.activate(rig.coreB, rig.phoneB)
        await settle { rig.device.starts.count == 1 }
        #expect(rig.session.activeCalls == [true])
    }
    #endif
}

private final class Heard: @unchecked Sendable {
    private let lock = NSLock()
    private var buffers: [(Int, Double)] = []
    func add(_ buffer: AVAudioPCMBuffer) {
        lock.withLock { buffers.append((Int(buffer.frameLength), buffer.format.sampleRate)) }
    }
    var frames: [Int] { lock.withLock { buffers.map(\.0) } }
    var rate: Double? { lock.withLock { buffers.first?.1 } }


}
