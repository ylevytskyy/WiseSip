#if os(iOS)
import AVFoundation
import CoreVideo
import Foundation
import Testing

@testable import WiseSip

// MARK: Fakes

private final class FakeSession: AudioSessioning, @unchecked Sendable {
    enum Entry: Equatable {
        case configure(AVAudioSession.Category, AVAudioSession.Mode)
        case activate
        case deactivate(notifyOthers: Bool)
        case speaker(Bool)
        case audioStops, audioStopped
    }

    private let lock = NSLock()
    private var log: [Entry] = []
    var entries: [Entry] { lock.withLock { log } }
    func record(_ entry: Entry) { lock.withLock { log.append(entry) } }

    func configure(
        category: AVAudioSession.Category, mode: AVAudioSession.Mode, options: AVAudioSession.CategoryOptions
    ) throws {
        record(.configure(category, mode))
        lock.withLock { configuredOptions = options }
    }

    private var configuredOptions: AVAudioSession.CategoryOptions = []
    var options: AVAudioSession.CategoryOptions { lock.withLock { configuredOptions } }

    func setActive(_ active: Bool, options: AVAudioSession.SetActiveOptions) throws {
        record(active ? .activate : .deactivate(notifyOthers: options.contains(.notifyOthersOnDeactivation)))
    }

    func overrideSpeaker(_ on: Bool) throws { record(.speaker(on)) }
}

private final class FakeAudio: AudioDriving, @unchecked Sendable {
    private let lock = NSLock()
    private var startCount = 0
    private var stopCount = 0
    private var session: FakeSession?
    private var held = false
    var starts: Int { lock.withLock { startCount } }
    var stops: Int { lock.withLock { stopCount } }
    /// The next stops are written into the session's log, where they begin and where they return, after `releaseStop`.
    func holdStop(_ log: FakeSession) { lock.withLock { (session, held) = (log, true) } }
    func releaseStop() { lock.withLock { held = false } }

    func start(microphone: Bool, into sink: @escaping MicrophoneSink) async throws { lock.withLock { startCount += 1 } }
    func stop() {
        let log = lock.withLock { session }
        log?.record(.audioStops)
        while lock.withLock({ held }) { Thread.sleep(forTimeInterval: 0.002) }
        log?.record(.audioStopped)
        lock.withLock { stopCount += 1 }
    }
    func play(_ samples: [Int16]) {}
}

private final class FakeCamera: CameraDriving, @unchecked Sendable {
    private let lock = NSLock()
    private var startCount = 0
    private var asked: [CameraPosition] = []
    private var held = false
    var starts: Int { lock.withLock { startCount } }
    /// The next start counts itself and then does not return until `release`.
    func hold() { lock.withLock { held = true } }
    func release() { lock.withLock { held = false } }
    var positions: [CameraPosition] { lock.withLock { asked } }
    var session: AVCaptureSession? { nil }

    func start(into sink: @escaping FrameSink) async throws {
        lock.withLock { startCount += 1 }
        while lock.withLock({ held }) { try await Task.sleep(for: .milliseconds(2)) }
    }
    func stop() {}
    func setPosition(_ position: CameraPosition) async throws { lock.withLock { asked.append(position) } }
}

@MainActor private func settle(_ until: @MainActor () -> Bool) async {
    for _ in 0..<400 {
        if until() { return }
        try? await Task.sleep(for: .milliseconds(5))
    }
}

/// A phone on a fake core with fake devices and a private notification center.
@MainActor private struct Rig {
    let core = FakeCore()
    let session = FakeSession()
    let audio = FakeAudio()
    let camera = FakeCamera()
    let center = NotificationCenter()
    let phone: Phone

    init() {
        let (audio, camera, session, center) = (audio, camera, session, center)
        phone = Phone(
            core: core, media: .automatic,
            drivers: MediaDrivers(
                audio: { audio }, camera: { camera }, session: SessionOwner(session), notifications: center))
    }

    /// Dials and answers call `id`; returns once the audio device runs.
    func activate(id: UInt64 = 1, video: Bool) async throws -> Call {
        let call = try phone.startCall(to: "1002", video: video)
        core.send(.call(.created, .fake(id: call.id, direction: .outgoing, state: .calling, video: video)))
        core.send(.call(.answered, .fake(id: call.id, direction: .outgoing, state: .active, video: video, answered: true)))
        await settle { call.state == .active && audio.starts == 1 }
        return call
    }

    func end(_ call: Call, video: Bool) async {
        core.send(
            .call(.ended, .fake(id: call.id, direction: .outgoing, state: .ended, video: video, end: .remoteHangup)))
        await settle { phone.calls.isEmpty }
    }

    func post(_ name: Notification.Name, _ info: [AnyHashable: Any]) async {
        center.post(name: name, object: nil, userInfo: info)
        try? await Task.sleep(for: .milliseconds(50))
    }
}

@MainActor @Suite struct AudioSessionTests {
    @Test func aCallConfiguresAndActivatesTheSessionForItsKind() async throws {
        let voice = Rig()
        _ = try await voice.activate(video: false)
        #expect(
            voice.session.entries == [.configure(.playAndRecord, .voiceChat), .activate, .speaker(false)])
        #expect(voice.session.options.contains(.allowBluetoothHFP))
        #expect(!voice.phone.isSpeakerOn)

        let video = Rig()
        _ = try await video.activate(video: true)
        #expect(video.session.entries == [.configure(.playAndRecord, .videoChat), .activate, .speaker(true)])
        #expect(video.phone.isSpeakerOn)
    }

    @Test func aSpeakerValueTheAppSetBeforeTheCallIsActiveSurvivesIt() async throws {
        let rig = Rig()
        rig.phone.isSpeakerOn = true
        _ = try await rig.activate(video: false)
        #expect(rig.phone.isSpeakerOn, "an audio call does not take back what the app set")
        #expect(rig.session.entries.last == .speaker(true))
    }

    @Test func aCallIsConfiguredWhenItIsCreatedAndNotAgainWhenItBecomesActive() async throws {
        let rig = Rig()
        let call = try rig.phone.startCall(to: "1002", video: false)
        rig.core.send(.call(.created, .fake(id: call.id, direction: .outgoing, state: .calling, video: false)))
        await settle { !rig.session.entries.isEmpty }
        // CallKit may activate the session before the call is active: the category and mode are set by then.
        #expect(rig.session.entries == [.configure(.playAndRecord, .voiceChat)])

        rig.core.send(
            .call(.answered, .fake(id: call.id, direction: .outgoing, state: .active, video: false, answered: true)))
        await settle { call.state == .active && rig.audio.starts == 1 }
        #expect(rig.session.entries == [.configure(.playAndRecord, .voiceChat), .activate, .speaker(false)])

        // A call that ends before it is active leaves nothing behind: the next call is configured again.
        let unanswered = Rig()
        let first = try unanswered.phone.startCall(to: "1002", video: true)
        unanswered.core.send(.call(.created, .fake(id: first.id, direction: .outgoing, state: .calling)))
        await settle { !unanswered.session.entries.isEmpty }
        await unanswered.end(first, video: true)
        unanswered.core.send(.call(.created, .fake(id: 2, direction: .outgoing, state: .calling, video: false)))
        await settle { unanswered.session.entries.count == 2 }
        #expect(
            unanswered.session.entries == [
                .configure(.playAndRecord, .videoChat), .configure(.playAndRecord, .voiceChat),
            ])
    }

    @Test func anInterruptionAndARouteChangeStopAndRestartTheAudioDriver() async throws {
        let rig = Rig()
        let call = try await rig.activate(video: false)
        #expect(call.state == .active)

        await rig.post(
            AVAudioSession.interruptionNotification,
            [AVAudioSessionInterruptionTypeKey: AVAudioSession.InterruptionType.began.rawValue])
        #expect(rig.audio.stops == 1)
        await rig.post(
            AVAudioSession.interruptionNotification,
            [
                AVAudioSessionInterruptionTypeKey: AVAudioSession.InterruptionType.ended.rawValue,
                AVAudioSessionInterruptionOptionKey: AVAudioSession.InterruptionOptions.shouldResume.rawValue,
            ])
        await settle { rig.audio.starts == 2 }
        #expect(rig.audio.stops == 1 && rig.audio.starts == 2)

        await rig.post(
            AVAudioSession.routeChangeNotification,
            [AVAudioSessionRouteChangeReasonKey: AVAudioSession.RouteChangeReason.newDeviceAvailable.rawValue])
        await settle { rig.audio.starts == 3 }
        #expect(rig.audio.stops == 2 && rig.audio.starts == 3)
    }

    @Test func theSessionIsDeactivatedWhenTheCallEndsAndLeftAloneWhenCallKitOwnsIt() async throws {
        // Off the main actor the audio stops; only then is the session deactivated, once, and other apps are told.
        let rig = Rig()
        rig.audio.holdStop(rig.session)
        let call = try await rig.activate(video: false)
        try? await Task.sleep(for: .milliseconds(50))
        await rig.end(call, video: false)
        await settle { rig.session.entries.last == .audioStops }
        try? await Task.sleep(for: .milliseconds(100))
        let running: [FakeSession.Entry] = [
            .configure(.playAndRecord, .voiceChat), .activate, .speaker(false), .audioStops,
        ]
        #expect(rig.session.entries == running, "nothing happens to the session while the audio stops")
        rig.audio.releaseStop()
        await settle { rig.session.entries.last == .deactivate(notifyOthers: true) }
        try? await Task.sleep(for: .milliseconds(100))
        #expect(rig.session.entries == running + [.audioStopped, .deactivate(notifyOthers: true)])

        let owned = Rig()
        owned.audio.holdStop(owned.session)
        owned.audio.releaseStop()
        let session = try #require(owned.phone.media.audioSession)
        session.ownsActivation = false
        let other = try await owned.activate(video: false)
        try? await Task.sleep(for: .milliseconds(50))
        await owned.end(other, video: false)
        await settle { owned.audio.stops == 1 }
        try? await Task.sleep(for: .milliseconds(100))  // a deactivation would come after the audio has stopped
        #expect(
            owned.session.entries == [
                .configure(.playAndRecord, .voiceChat), .speaker(false), .audioStops, .audioStopped,
            ])
    }

    /// Every phone and every `Accounts` without drivers of its own gets the same owner of the session. (Nothing is opened:
    /// the session is touched only by a call.)
    @Test func theProcessHasOneOwnerOfItsAudioSession() throws {
        let one = try #require(MediaDrivers.realSystem.session), other = try #require(MediaDrivers.realSystem.session)
        #expect(one === other && one === SessionOwner.system)
    }

    @Test func switchingTheCameraDuringAVideoCallAsksTheDriverForTheBackDevice() async throws {
        let rig = Rig()
        let call = try await rig.activate(video: true)
        await settle { rig.camera.starts == 1 }
        rig.phone.cameraPosition = .back
        await settle { !rig.camera.positions.isEmpty }
        #expect(rig.camera.positions == [.back])
        #expect(call.state == .active && rig.camera.starts == 1)
    }

    @Test func aCameraSwitchWhileTheCameraIsStillStartingReachesTheDriverOnceItRuns() async throws {
        let rig = Rig()
        rig.camera.hold()
        _ = try await rig.activate(video: true)
        await settle { rig.camera.starts == 1 }
        rig.phone.cameraPosition = .back
        rig.camera.release()
        await settle { !rig.camera.positions.isEmpty }
        #expect(rig.camera.positions == [.back])
    }
}
#endif
