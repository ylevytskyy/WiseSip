#if os(iOS)
import AVFoundation
import Foundation
import Testing

@testable import WiseSip
@testable import WiseSipCallKit

// MARK: Fakes

@MainActor private final class FakeProvider: CallProviding {
    enum Entry: Equatable {
        case incoming(UUID, handle: String, video: Bool)
        case start(UUID, handle: String, video: Bool)
        case startedConnecting(UUID)
        case connected(UUID)
        case ended(UUID, SystemEndReason)
        case answerRequested(UUID)
    }

    private(set) var entries: [Entry] = []

    func reportIncoming(uuid: UUID, handle: String, hasVideo: Bool) async throws {
        entries.append(.incoming(uuid, handle: handle, video: hasVideo))
    }

    func requestStart(uuid: UUID, handle: String, hasVideo: Bool) async throws {
        entries.append(.start(uuid, handle: handle, video: hasVideo))
    }

    func requestAnswer(uuid: UUID) async throws { entries.append(.answerRequested(uuid)) }

    func reportStartedConnecting(uuid: UUID) { entries.append(.startedConnecting(uuid)) }
    func reportConnected(uuid: UUID) { entries.append(.connected(uuid)) }
    func reportEnded(uuid: UUID, reason: SystemEndReason) { entries.append(.ended(uuid, reason)) }

    var firstUUID: UUID? {
        entries.lazy.compactMap { entry -> UUID? in
            switch entry {
            case .incoming(let id, _, _), .start(let id, _, _): id
            default: nil
            }
        }.first
    }
}

private final class FakeSession: AudioSessioning, @unchecked Sendable {
    private let lock = NSLock()
    private var activations = 0
    private var deactivations = 0
    var deactivated: Int { lock.withLock { deactivations } }
    private var modes: [AVAudioSession.Mode] = []
    var activated: Int { lock.withLock { activations } }
    /// The modes the session was configured with, in order.
    var configured: [AVAudioSession.Mode] { lock.withLock { modes } }
    func configure(
        category: AVAudioSession.Category, mode: AVAudioSession.Mode, options: AVAudioSession.CategoryOptions
    ) throws { lock.withLock { modes.append(mode) } }
    func setActive(_ active: Bool, options: AVAudioSession.SetActiveOptions) throws {
        lock.withLock { if active { activations += 1 } else { deactivations += 1 } }
    }
    func overrideSpeaker(_ on: Bool) throws {}
}

private final class FakeAudio: AudioDriving, @unchecked Sendable {
    private let lock = NSLock()
    private var startCount = 0
    private var stopCount = 0
    var starts: Int { lock.withLock { startCount } }
    var stops: Int { lock.withLock { stopCount } }
    func start(microphone: Bool, into sink: @escaping MicrophoneSink) async throws { lock.withLock { startCount += 1 } }
    func stop() { lock.withLock { stopCount += 1 } }
    func play(_ samples: [Int16]) {}
}

private final class FakeCamera: CameraDriving, @unchecked Sendable {
    var session: AVCaptureSession? { nil }
    func start(into sink: @escaping FrameSink) async throws {}
    func stop() {}
    func setPosition(_ position: CameraPosition) async throws {}
}

@MainActor private func settle(_ until: @MainActor () -> Bool) async {
    for _ in 0..<400 {
        if until() { return }
        try? await Task.sleep(for: .milliseconds(5))
    }
}

/// A phone on a fake core, a fake provider and fake devices, with the controller on them.
@MainActor private struct Rig {
    let core = FakeCore()
    let provider = FakeProvider()
    let session = FakeSession()
    let audio = FakeAudio()
    let phone: Phone
    let controller: SystemCallController

    init(holdTimeout: Duration = .seconds(5)) {
        let (audio, session) = (audio, session)
        phone = Phone(
            core: core, media: .synthetic,
            drivers: MediaDrivers(audio: { audio }, camera: { FakeCamera() }, session: SessionOwner(session)))
        controller = SystemCallController(phone: phone, provider: provider, holdTimeout: holdTimeout)
    }

    /// An incoming call (id 1) that the provider has been told of.
    func incoming(video: Bool = true) async throws -> (call: Call, uuid: UUID) {
        core.send(.call(.created, .fake(id: 1, direction: .incoming, state: .incoming, video: video, remote: "1002")))
        await settle { provider.firstUUID != nil }
        return (try #require(phone.incomingCall), try #require(provider.firstUUID))
    }

    /// The incoming call, answered: active.
    func active(video: Bool = true, held: Bool = false) async throws -> (call: Call, uuid: UUID) {
        let made = try await incoming(video: video)
        core.send(.call(.answered, .fake(id: 1, direction: .incoming, state: .active, video: video, held: held)))
        await settle { made.call.state == .active }
        return made
    }

    /// Performs `action`; sends `event` once the core has seen `command` (a hold changes the flag only then).
    func perform(
        _ action: SystemCallAction, after command: FakeCore.Command? = nil, send event: CoreEvent? = nil
    ) async -> Bool {
        let result = Task { @MainActor in await controller.perform(action) }
        if let command, let event {
            await settle { core.commands.contains(command) }
            core.send(event)
        }
        return await result.value
    }
}

@MainActor @Suite struct SystemCallControllerTests {
    @Test func anIncomingVideoCallIsReportedAndAnsweredFromTheSystemScreen() async throws {
        let rig = Rig()
        let (_, uuid) = try await rig.incoming(video: true)
        #expect(rig.provider.entries == [.incoming(uuid, handle: "1002", video: true)])

        #expect(await rig.perform(.answer(uuid)))
        #expect(rig.core.commands == [.answer(1, video: true)])

        rig.core.refuseCommands(with: .wrongState)
        #expect(await rig.perform(.answer(uuid)) == false)
    }

    @Test func aCallTheAppAnswersItselfIsAnsweredToTheSystemSoThatItActivatesTheAudioSession() async throws {
        let rig = Rig()
        let (call, uuid) = try await rig.incoming(video: false)
        try call.answer(video: false)
        rig.core.send(.call(.answered, .fake(id: 1, direction: .incoming, state: .active, video: false)))
        await settle { rig.provider.entries.contains(.answerRequested(uuid)) }
        #expect(rig.provider.entries.last == .answerRequested(uuid))

        // The system's answer action that follows finds the call active: fulfilled, the core is not asked again.
        #expect(await rig.perform(.answer(uuid)))
        #expect(rig.core.commands == [.answer(1, video: false)])
        #expect(rig.provider.entries.filter { $0 == .answerRequested(uuid) }.count == 1)
    }

    @Test func aCallTheSystemAnsweredIsNotAnsweredToTheSystemAgain() async throws {
        let rig = Rig()
        let (call, uuid) = try await rig.incoming(video: false)
        #expect(await rig.perform(.answer(uuid)))
        rig.core.send(.call(.answered, .fake(id: 1, direction: .incoming, state: .active, video: false)))
        await settle { call.state == .active }
        try? await Task.sleep(for: .milliseconds(50))
        #expect(rig.provider.entries == [.incoming(uuid, handle: "1002", video: false)])
        #expect(rig.core.commands == [.answer(1, video: false)])
    }

    @Test func endHoldUnholdMuteAndDTMFReachTheCoreAndAreFulfilled() async throws {
        struct Row {
            let name: String
            let held: Bool
            let action: (UUID) -> SystemCallAction
            let command: FakeCore.Command
            let event: CoreEvent?
        }
        let held = CoreEvent.call(.held, .fake(id: 1, direction: .incoming, state: .active, held: true))
        let resumed = CoreEvent.call(.resumed, .fake(id: 1, direction: .incoming, state: .active, held: false))
        let rows = [
            Row(name: "end", held: false, action: { .end($0) }, command: .hangUp(1), event: nil),
            Row(name: "hold", held: false, action: { .hold($0, true) }, command: .hold(1), event: held),
            Row(name: "unhold", held: true, action: { .hold($0, false) }, command: .resume(1), event: resumed),
            Row(name: "mute", held: false, action: { .mute($0, true) }, command: .muted(true), event: nil),
            Row(name: "dtmf", held: false, action: { .dtmf($0, "5") }, command: .dtmf(1, "5"), event: nil),
        ]
        for row in rows {
            let rig = Rig(holdTimeout: .milliseconds(200))
            let (_, uuid) = try await rig.active(held: row.held)
            let ok = await rig.perform(row.action(uuid), after: row.command, send: row.event)
            #expect(ok, "\(row.name) is fulfilled")
            #expect(rig.core.commands.last == row.command, "\(row.name) reaches the core")
        }

        // A hold the core never confirms fails when the time is up.
        let rig = Rig(holdTimeout: .milliseconds(100))
        let (_, uuid) = try await rig.active()
        #expect(await rig.perform(.hold(uuid, true)) == false)
    }

    @Test func anOutgoingCallIsRequestedConnectingAndConnectedAndEndsAreToldByKind() async throws {
        let rig = Rig()
        _ = try rig.phone.startCall(to: "1002", video: true)
        await settle { rig.provider.firstUUID != nil }
        let uuid = try #require(rig.provider.firstUUID)
        rig.core.send(.call(.created, .fake(id: 1, direction: .outgoing, state: .calling)))
        rig.core.send(.call(.ringing, .fake(id: 1, direction: .outgoing, state: .ringing)))
        await settle { rig.provider.entries.contains(.startedConnecting(uuid)) }
        rig.core.send(.call(.answered, .fake(id: 1, direction: .outgoing, state: .active, answered: true)))
        await settle { rig.provider.entries.contains(.connected(uuid)) }
        #expect(
            rig.provider.entries == [
                .start(uuid, handle: "1002", video: true), .startedConnecting(uuid), .connected(uuid),
            ])

        let table: [(CoreEndKind, SystemEndReason)] = [
            (.remoteHangup, .remoteEnded), (.missed, .unanswered), (.network, .failed),
        ]
        for (kind, reason) in table {
            let rig = Rig()
            let (_, uuid) = try await rig.incoming()
            rig.core.send(.call(.ended, .fake(id: 1, direction: .incoming, state: .ended, end: kind)))
            await settle { rig.provider.entries.count == 2 }
            #expect(rig.provider.entries.last == .ended(uuid, reason), "\(kind)")
        }
    }

    @Test func theSystemsAudioSessionStartsAndStopsTheAudioDeviceAndTheSdkNeverActivatesIt() async throws {
        let rig = Rig()
        let (call, _) = try await rig.active(video: false)
        #expect(call.state == .active)
        try? await Task.sleep(for: .milliseconds(50))
        #expect(rig.audio.starts == 0, "no device before the system activates the session")

        rig.controller.audioSessionDidActivate()
        await settle { rig.audio.starts == 1 }
        rig.controller.audioSessionDidDeactivate()
        await settle { rig.audio.stops == 1 }
        #expect(rig.audio.starts == 1 && rig.audio.stops == 1)
        #expect(rig.session.activated == 0)
    }

    /// A phone on `owner` with CallKit, whose call is up and whose audio runs (the system activated the session).
    private func talking(_ owner: SessionOwner, _ audio: FakeAudio, _ core: FakeCore) async -> Talking {
        let phone = Phone(
            core: core, media: .synthetic,
            drivers: MediaDrivers(audio: { audio }, camera: { FakeCamera() }, session: owner))
        let controller = SystemCallController(phone: phone, provider: FakeProvider())
        core.send(.call(.created, .fake(id: 1, direction: .incoming, state: .active, video: false)))
        await settle { !phone.calls.isEmpty }
        controller.audioSessionDidActivate()
        await settle { audio.starts == 1 }
        try? await Task.sleep(for: .milliseconds(50))
        return Talking(phone: phone, controller: controller)
    }

    @MainActor private final class Talking {
        let phone: Phone
        var controller: SystemCallController?
        init(phone: Phone, controller: SystemCallController) { (self.phone, self.controller) = (phone, controller) }
    }

    /// Whether a call without CallKit that comes and goes now is followed by a deactivation: no use of CallKit is left.
    private func aLaterCallDeactivates(_ owner: SessionOwner, _ session: FakeSession) async -> Bool {
        let before = session.deactivated, audio = FakeAudio(), core = FakeCore()
        let phone = Phone(
            core: core, media: .synthetic,
            drivers: MediaDrivers(audio: { audio }, camera: { FakeCamera() }, session: owner))
        core.send(.call(.created, .fake(id: 1, direction: .incoming, state: .active, video: false)))
        await settle { audio.starts == 1 }
        core.send(.call(.ended, .fake(id: 1, direction: .incoming, state: .ended, video: false, end: .remoteHangup)))
        await settle { phone.calls.isEmpty && audio.stops == 1 }
        try? await Task.sleep(for: .milliseconds(100))
        return session.deactivated > before
    }

    /// Every way in which the provider stops telling a phone of the session ends the system's use, while the phone is kept:
    /// a reset, a provider that turns to another phone, and a controller that goes. The same phone again changes nothing.
    @Test(arguments: ["reset", "other phone", "released", "same phone"])
    func aProviderThatTellsNothingMoreEndsTheSystemsUse(how: String) async throws {
        let session = FakeSession(), owner = SessionOwner(session), audio = FakeAudio(), core = FakeCore()
        let rig = await talking(owner, audio, core)
        let phone = rig.phone
        #expect(audio.starts == 1)
        if how == "reset" {
            rig.controller?.providerDidReset()
            await settle { audio.stops == 1 }
            #expect(audio.stops == 1 && core.commands.contains(.hangUp(1)))
        }
        core.send(.call(.ended, .fake(id: 1, direction: .incoming, state: .ended, video: false, end: .remoteHangup)))
        await settle { phone.calls.isEmpty && audio.stops == 1 }
        let next = Phone(core: FakeCore(), media: .synthetic, drivers: MediaDrivers(
            audio: { FakeAudio() }, camera: { FakeCamera() }, session: owner))
        switch how {
        case "other phone":
            rig.controller?.attach(phone: next)
            rig.controller?.audioSessionDidDeactivate()
        case "released": rig.controller = nil
        case "same phone": rig.controller?.attach(phone: phone)
        default: break
        }
        try? await Task.sleep(for: .milliseconds(100))
        #expect(await aLaterCallDeactivates(owner, session) == (how != "same phone"))
        #expect(session.activated == 1, "the SDK activated only for the later call")
        withExtendedLifetime((rig, next)) {}
    }

    /// A second provider for the same phone (a second `enableCallKit`): the first, as it goes, leaves the second's use.
    @Test func aReplacedProviderTakesNothingFromItsSuccessor() async throws {
        let session = FakeSession(), owner = SessionOwner(session), audio = FakeAudio(), core = FakeCore()
        let rig = await talking(owner, audio, core)
        let phone = rig.phone
        let second = SystemCallController(phone: phone, provider: FakeProvider())
        second.audioSessionDidActivate()
        rig.controller = nil
        try? await Task.sleep(for: .milliseconds(100))
        #expect(await aLaterCallDeactivates(owner, session) == false)
        #expect(audio.stops == 0, "the audio of the call was cut")
        second.audioSessionDidDeactivate()
        await settle { audio.stops == 1 }
        #expect(await aLaterCallDeactivates(owner, session))
        withExtendedLifetime((phone, second)) {}
    }

    @Test func aHoldOrResumeTheCoreReportsAsFailedFailsTheSystemsRequestAtOnce() async throws {
        let rows: [(name: String, held: Bool, action: (UUID) -> SystemCallAction, command: FakeCore.Command)] = [
            ("hold", false, { .hold($0, true) }, .hold(1)), ("resume", true, { .hold($0, false) }, .resume(1)),
        ]
        for row in rows {
            let rig = Rig()  // the five seconds of the system's request are never reached
            let (_, uuid) = try await rig.active(held: row.held)
            let failed = CoreEvent.call(.holdFailed, .fake(id: 1, direction: .incoming, state: .active, held: row.held))
            let started = ContinuousClock.now
            let ok = await rig.perform(row.action(uuid), after: row.command, send: failed)
            #expect(ok == false, "\(row.name) fails")
            #expect(ContinuousClock.now - started < .seconds(2), "\(row.name) fails without waiting for the time")
        }
    }

    @Test func aPhoneWithCallKitEnabledIsReleasedWithItsLastReference() async throws {
        weak var released: Phone?
        func enable() {
            let phone = Phone(
                core: FakeCore(), media: .synthetic,
                drivers: MediaDrivers(
                    audio: { FakeAudio() }, camera: { FakeCamera() }, session: SessionOwner(FakeSession())))
            phone.enableCallKit()
            released = phone
        }
        enable()
        await settle { released == nil }
        #expect(released == nil)
    }

    @Test func theSessionIsConfiguredWhenTheCallIsCreatedBeforeTheSystemActivatesIt() async throws {
        let rig = Rig()
        _ = try await rig.incoming(video: false)
        // Apple: the category and mode are set before CallKit activates the session (provider(_:didActivate:)).
        #expect(rig.session.configured == [.voiceChat], "configured before any activation")
        #expect(rig.audio.starts == 0)

        rig.controller.audioSessionDidActivate()
        await settle { rig.audio.starts == 0 }
        #expect(rig.session.configured == [.voiceChat])
        #expect(rig.session.activated == 0)
    }

    @Test func anEndTheCoreRefusesLeavesTheSystemToBeToldWhenTheCallEndsLater() async throws {
        let rig = Rig()
        let (_, uuid) = try await rig.active()
        rig.core.refuseCommands(with: .wrongState)
        #expect(await rig.perform(.end(uuid)) == false)
        rig.core.refuseCommands(with: nil)
        rig.core.send(.call(.ended, .fake(id: 1, direction: .incoming, state: .ended, end: .remoteHangup)))
        await settle { rig.provider.entries.contains(.ended(uuid, .remoteEnded)) }
        #expect(rig.provider.entries.last == .ended(uuid, .remoteEnded))
    }
}
#endif
