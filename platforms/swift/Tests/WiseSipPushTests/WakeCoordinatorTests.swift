#if os(iOS)
import AVFoundation
import CWiseSip
import Foundation
import Testing

@testable import WiseSip
@testable import WiseSipCallKit
@testable import WiseSipPush

// MARK: Fakes (used by GatewayClientTests too)
/// The order in which the fakes were told things.
@MainActor final class Log {
    private(set) var lines: [String] = []
    func add(_ line: String) { lines.append(line) }
}

@MainActor final class FakeProvider: CallProviding {
    enum Entry: Equatable {
        case incoming(UUID, handle: String, video: Bool)
        case start(UUID)
        case ended(UUID, SystemEndReason)
        case answerRequested(UUID)
    }

    private(set) var entries: [Entry] = []
    private let log: Log?
    init(log: Log? = nil) { self.log = log }

    var incomingUUIDs: [UUID] { entries.compactMap { if case .incoming(let id, _, _) = $0 { id } else { nil } } }

    func reportIncoming(uuid: UUID, handle: String, hasVideo: Bool) async throws {
        log?.add("provider.incoming")
        entries.append(.incoming(uuid, handle: handle, video: hasVideo))
    }
    func requestStart(uuid: UUID, handle: String, hasVideo: Bool) async throws { entries.append(.start(uuid)) }
    func requestAnswer(uuid: UUID) async throws { entries.append(.answerRequested(uuid)) }
    func reportStartedConnecting(uuid: UUID) {}
    func reportConnected(uuid: UUID) {}
    func reportEnded(uuid: UUID, reason: SystemEndReason) { entries.append(.ended(uuid, reason)) }
}

private final class FakeSession: AudioSessioning, @unchecked Sendable {
    func configure(
        category: AVAudioSession.Category, mode: AVAudioSession.Mode, options: AVAudioSession.CategoryOptions
    ) throws {}
    func setActive(_ active: Bool, options: AVAudioSession.SetActiveOptions) throws {}
    func overrideSpeaker(_ on: Bool) throws {}
}

private final class FakeAudio: AudioDriving, @unchecked Sendable {
    func start(microphone: Bool, into sink: @escaping MicrophoneSink) async throws {}
    func stop() {}
    func play(_ samples: [Int16]) {}
}

private final class FakeCamera: CameraDriving, @unchecked Sendable {
    var session: AVCaptureSession? { nil }
    func start(into sink: @escaping FrameSink) async throws {}
    func stop() {}
    func setPosition(_ position: CameraPosition) async throws {}
}

/// A `CoreBridging` whose events a test sends by hand and whose commands are recorded.
final class FakeCore: CoreBridging, @unchecked Sendable {
    enum Command: Equatable { case answer(UInt64, video: Bool), hangUp(UInt64) }

    let events: AsyncStream<CoreEvent>
    private let continuation: AsyncStream<CoreEvent>.Continuation
    private let lock = NSLock()
    private var log: [Command] = []
    var onAudio: CoreAudioHandler?
    var onVideo: CoreVideoHandler?

    init() { (events, continuation) = AsyncStream.makeStream() }

    var commands: [Command] { lock.withLock { log } }
    func send(_ event: CoreEvent) { continuation.yield(event) }
    private func record(_ command: Command) { lock.withLock { log.append(command) } }

    func dial(_ target: String, video: Bool) throws(PhoneError) -> UInt64 { 1 }
    func answer(call: UInt64, video: Bool) throws(PhoneError) { record(.answer(call, video: video)) }
    func decline(call: UInt64) throws(PhoneError) {}
    func hangUp(call: UInt64) throws(PhoneError) { record(.hangUp(call)) }
    func hold(call: UInt64) throws(PhoneError) {}
    func resume(call: UInt64) throws(PhoneError) {}
    func sendDTMF(call: UInt64, digits: String) throws(PhoneError) {}
    func setMuted(_ muted: Bool) throws(PhoneError) {}
    func setCameraEnabled(_ enabled: Bool) throws(PhoneError) {}
    func setInputs(audio: CoreAudioInput, video: CoreVideoInput) {}
    func stats(call: UInt64) async -> CallStats? { nil }
    func stop() async { continuation.finish() }

    /// The Core's report of an incoming call with this SIP Call-ID.
    func incoming(id: UInt64 = 1, sipCallID: String, video: Bool = true) {
        var info = CoreCallInfo(WsCallInfo())
        info.id = id
        info.direction = .incoming
        info.state = .incoming
        info.video = video
        info.remote = "1063"
        info.sipCallID = sipCallID
        send(CoreEvent(kind: .call, change: .created, registration: CoreRegistration(state: .registered, expires: 300), call: info))
    }
}

@MainActor func makePhone(_ core: FakeCore) -> Phone {
    Phone(
        core: core, media: .synthetic,
        drivers: MediaDrivers(audio: { FakeAudio() }, camera: { FakeCamera() }, session: SessionOwner(FakeSession())))
}

@MainActor func settle(_ until: @MainActor () -> Bool) async {
    for _ in 0..<400 {
        if until() { return }
        try? await Task.sleep(for: .milliseconds(5))
    }
}

// MARK: Tests

/// The clock of the 10 s wait: it runs out when the test says so.
private final class Clock: @unchecked Sendable {
    private let lock = NSLock()
    private var waiting: [CheckedContinuation<Void, Never>] = []
    private var open = false
    func sleep(_ duration: Duration) async {
        await withCheckedContinuation { continuation in
            let ready = lock.withLock {
                if !open { waiting.append(continuation) }
                return open
            }
            if ready { continuation.resume() }
        }
    }
    func runOut() {
        let all = lock.withLock {
            open = true
            return waiting
        }
        for continuation in all { continuation.resume() }
    }
}

/// The coordinator over a fake system provider and a phone on a fake core; `ensurePhone` attaches the phone as PushCalls does.
@MainActor private struct Rig {
    let log = Log()
    let provider: FakeProvider
    let core = FakeCore()
    let phone: Phone
    let screen: SystemCallController
    let coordinator: WakeCoordinator
    let clock = Clock()
    let gaveUp = Log()

    init() {
        let log = log
        let provider = FakeProvider(log: log)
        let core = core
        let phone = makePhone(core)
        let screen = SystemCallController(phone: nil, provider: provider)
        let clock = clock
        let gaveUp = gaveUp
        self.provider = provider
        self.phone = phone
        self.screen = screen
        coordinator = WakeCoordinator(
            screen: screen,
            ensurePhone: {
                log.add("phone.start")
                screen.attach(phone: phone)
            }, giveUpAfter: .seconds(10), sleep: { await clock.sleep($0) }, onGaveUp: { gaveUp.add("gave up") })
    }

    static let push = WakePush(callID: "sip-call-1", caller: "1063", video: true)
}

@MainActor @Suite struct WakeCoordinatorTests {
    @Test func aPushIsReportedBeforeAnythingElseAndTheInviteIsTiedToIt() async throws {
        let rig = Rig()
        await rig.coordinator.handle(Rig.push)
        #expect(rig.log.lines == ["provider.incoming", "phone.start"])
        #expect(rig.core.commands.isEmpty)
        let uuid = try #require(rig.provider.incomingUUIDs.first)
        #expect(rig.provider.entries == [.incoming(uuid, handle: "1063", video: true)])

        rig.core.incoming(sipCallID: "sip-call-1")
        await settle { rig.screen.hasCall(uuid: uuid) }
        #expect(rig.screen.hasCall(uuid: uuid))
        // Not reported a second time (the controller's own report of a new call would add one).
        try? await Task.sleep(for: .milliseconds(100))
        #expect(rig.provider.incomingUUIDs == [uuid])

        #expect(await rig.screen.perform(.answer(uuid)))
        #expect(rig.core.commands == [.answer(1, video: true)])
    }

    @Test func anAnswerGivenBeforeTheCallArrivesIsCarriedOutWhenItDoes() async throws {
        let rig = Rig()
        await rig.coordinator.handle(Rig.push)
        let uuid = try #require(rig.provider.incomingUUIDs.first)
        let answered = Task { @MainActor in await rig.screen.perform(.answer(uuid)) }
        try? await Task.sleep(for: .milliseconds(50))
        #expect(rig.core.commands.isEmpty)

        rig.core.incoming(sipCallID: "sip-call-1")
        await settle { !rig.core.commands.isEmpty }
        #expect(rig.core.commands == [.answer(1, video: true)])
        #expect(await answered.value)
        #expect(rig.provider.incomingUUIDs == [uuid])
    }

    @Test func noCallWithinTheWaitEndsTheReportedCallAsFailed() async throws {
        let rig = Rig()
        await rig.coordinator.handle(Rig.push)
        let uuid = try #require(rig.provider.incomingUUIDs.first)
        let answered = Task { @MainActor in await rig.screen.perform(.answer(uuid)) }
        try? await Task.sleep(for: .milliseconds(20))
        #expect(rig.provider.entries == [.incoming(uuid, handle: "1063", video: true)])

        rig.clock.runOut()
        await settle { rig.provider.entries.count == 2 }
        #expect(rig.provider.entries.last == .ended(uuid, .failed))
        #expect(rig.gaveUp.lines == ["gave up"])
        // The system's answer that waited for the call fails.
        #expect(await answered.value == false)
    }

    @Test func aCallThatArrivedIsNotEndedWhenTheWaitRunsOut() async throws {
        let rig = Rig()
        await rig.coordinator.handle(Rig.push)
        let uuid = try #require(rig.provider.incomingUUIDs.first)
        rig.core.incoming(sipCallID: "sip-call-1")
        await settle { rig.screen.hasCall(uuid: uuid) }
        rig.clock.runOut()
        try? await Task.sleep(for: .milliseconds(100))
        #expect(rig.provider.entries == [.incoming(uuid, handle: "1063", video: true)])
        #expect(rig.gaveUp.lines.isEmpty)
    }

    @Test func theSamePushTwiceIsReportedAndEndedAtOnce() async throws {
        let rig = Rig()
        await rig.coordinator.handle(Rig.push)
        await rig.coordinator.handle(Rig.push)
        let uuids = rig.provider.incomingUUIDs
        #expect(uuids.count == 2)
        #expect(rig.provider.entries == [
            .incoming(uuids[0], handle: "1063", video: true),
            .incoming(uuids[1], handle: "1063", video: true),
            .ended(uuids[1], .remoteEnded),
        ])
    }

    @Test func aPushWithoutACallIsStillReportedAndEnded() async throws {
        let rig = Rig()
        await rig.coordinator.handle(nil)
        let uuid = try #require(rig.provider.incomingUUIDs.first)
        #expect(rig.provider.entries.last == .ended(uuid, .failed))
    }

    @Test func thePayloadIsReadAsAPNsAndAsWebhookDeliverIt() {
        let webhook: [AnyHashable: Any] = ["call_id": "c1", "caller": "1063", "caller_name": "Ann", "video": true, "platform": "webhook"]
        let apns: [AnyHashable: Any] = ["wisesip": ["call_id": "c1", "caller": "1063", "caller_name": "Ann", "video": true]]
        let fcm: [AnyHashable: Any] = ["call_id": "c1", "caller": "1063", "caller_name": "Ann", "video": "true"]
        let expected = WakePush(callID: "c1", caller: "1063", callerName: "Ann", video: true)
        #expect(WakePush(payload: webhook) == expected)
        #expect(WakePush(payload: apns) == expected)
        #expect(WakePush(payload: fcm) == expected)
        #expect(WakePush(payload: ["caller": "1063"]) == nil)
    }
}
#endif
