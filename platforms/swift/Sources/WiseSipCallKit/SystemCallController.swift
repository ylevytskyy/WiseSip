#if os(iOS)
import Foundation
import Observation
import WiseSip

/// What the system asks of a call.
enum SystemCallAction: Equatable, Sendable {
    case answer(UUID), end(UUID), hold(UUID, Bool), mute(UUID, Bool), dtmf(UUID, String), start(UUID)
}

/// Keeps the system's call screen and the phone's calls in step: one UUID per call id, the system's actions
/// onto the call, the call's changes onto the provider.
@MainActor package final class SystemCallController {
    private struct Entry {
        let call: Call
        let uuid: UUID
        var startedConnecting = false
        var connected = false
        /// The user ended it on the system screen: the system knows already.
        var endedBySystem = false
        /// The system answered it, or was asked to: it activates the audio session after that.
        var answerKnownToSystem = false
    }

    /// Weak: the phone keeps its controller (`Phone.enableCallKit`).
    private weak var phone: Phone?
    private let provider: any CallProviding
    private let holdTimeout: Duration
    private var entries: [UInt64: Entry] = [:]
    /// Counts the phones this controller was given: an observation of an earlier phone ends.
    private var generation = 0
    /// The number that the phone's media gave this provider (`MediaController.useExternalAudioSession`).
    private var attachment = 0
    /// The calls a push announced, by the SIP Call-ID of their INVITE: reported to the system already, the phone has
    /// not seen the INVITE yet.
    private var expected: [String: UUID] = [:]
    /// An answer the system gave to a pushed call before its INVITE arrived: carried out when it does.
    private var waitingAnswers: [UUID: CheckedContinuation<Bool, Never>] = [:]

    init(phone: Phone?, provider: any CallProviding, holdTimeout: Duration = .seconds(5)) {
        self.provider = provider
        self.holdTimeout = holdTimeout
        if let phone { attach(phone: phone) }
    }

    /// The system provider and a controller of it, with no phone yet: a push reports its call before the phone exists.
    package static func system(_ configuration: CallKitConfiguration) -> SystemCallController {
        let provider = SystemCallProvider(configuration: configuration)
        let controller = SystemCallController(phone: nil, provider: provider)
        provider.attach(controller)
        return controller
    }

    #if targetEnvironment(simulator)
    /// A controller whose system screen is nobody: the simulator ends a call that CallKit shows and that the app answered
    /// after about a second (it never activates the audio session), so the stage that runs on it leaves CallKit out.
    package static func silent() -> SystemCallController { SystemCallController(phone: nil, provider: SilentCallProvider()) }
    #endif

    /// Shows the calls of `phone` on the system's call screen (instead of the phone it had; the audio session is the system's).
    /// What the system does to the session is told to `phone` from now on, so the old phone's part in it ends.
    package func attach(phone: Phone) {
        if self.phone !== phone {
            self.phone?.media.systemDetached(attachment)
            attachment = phone.media.useExternalAudioSession()
        }
        self.phone = phone
        generation += 1
        observe(generation: generation)
    }

    deinit {
        // Without this controller nobody tells the phone of a deactivation (a newer controller's part is not touched).
        guard let phone else { return }
        let attachment = attachment
        Task { @MainActor in phone.media.systemDetached(attachment) }
    }

    // MARK: Calls that a push announced

    /// Reports an incoming call to the system before the phone has the INVITE. `sipCallID` (when not nil) is what ties the
    /// INVITE to this call later: the phone's call with that Call-ID is not reported a second time (`adopt(call:uuid:)`).
    package func reportPushedCall(uuid: UUID, sipCallID: String?, caller: String, video: Bool) async throws {
        if let sipCallID { expected[sipCallID] = uuid }
        do { try await provider.reportIncoming(uuid: uuid, handle: caller, hasVideo: video) } catch {
            if let sipCallID { expected[sipCallID] = nil }
            throw error
        }
    }

    /// Ends a call that no INVITE came for (`failed`), or that was reported as a second time (`failed` false).
    package func endPushedCall(uuid: UUID, failed: Bool) {
        expected = expected.filter { $0.value != uuid }
        waitingAnswers.removeValue(forKey: uuid)?.resume(returning: false)
        provider.reportEnded(uuid: uuid, reason: failed ? .failed : .remoteEnded)
    }

    /// Whether the phone's call is tied to `uuid`.
    package func hasCall(uuid: UUID) -> Bool { id(uuid) != nil }

    /// Ties the phone's `call` to the call the system shows as `uuid`: the system is not told of it a second time. An
    /// answer given on the system screen before this point is carried out now.
    package func adopt(call: Call, uuid: UUID) {
        expected = expected.filter { $0.value != uuid }
        var entry = Entry(call: call, uuid: uuid)
        if let waiting = waitingAnswers.removeValue(forKey: uuid) {
            entry.answerKnownToSystem = true
            waiting.resume(returning: (try? call.answer(video: call.hasVideo)) != nil)
        }
        entries[call.id] = entry
    }

    // MARK: From the system

    /// Does what the system asked; true when the action is to be fulfilled, false when it is to fail.
    func perform(_ action: SystemCallAction) async -> Bool {
        switch action {
        case .start: return true
        case .mute(_, let muted):
            phone?.isMuted = muted
            return true
        case .answer(let uuid):
            // A pushed call whose INVITE has not arrived: the system's action waits for it (a failure of the call, or
            // its end, fails the action).
            if id(uuid) == nil, expected.values.contains(uuid) {
                return await withCheckedContinuation { waitingAnswers[uuid] = $0 }
            }
            guard let id = id(uuid), let call = entries[id]?.call else { return false }
            entries[id]?.answerKnownToSystem = true
            // The app answered already and asked the system to answer too (`requestAnswer`): only the system is left.
            if call.state == .active { return true }
            guard (try? call.answer(video: call.hasVideo)) != nil else {
                entries[id]?.answerKnownToSystem = false
                return false
            }
            return true
        case .end(let uuid):
            guard let id = id(uuid), let call = entries[id]?.call else { return false }
            do { try call.hangUp() } catch { return false }
            // Only an end the core took is the system's own: a refused one is still told to the system later.
            entries[id]?.endedBySystem = true
            return true
        case .dtmf(let uuid, let digits):
            guard let call = call(uuid) else { return false }
            return (try? call.sendDTMF(digits)) != nil
        case .hold(let uuid, let on):
            guard let call = call(uuid) else { return false }
            let failures = call.holdFailures
            do {
                if on { try call.hold() } else { try call.resume() }
            } catch { return false }
            // The core confirms with the call's flag and refuses with hold-failed; without either the time runs out.
            let deadline = ContinuousClock.now + holdTimeout
            while call.isOnHold != on {
                if call.holdFailures != failures { return false }
                if case .ended = call.state { return false }
                if ContinuousClock.now >= deadline { return false }
                try? await Task.sleep(for: .milliseconds(10))
            }
            return true
        }
    }

    /// The system activated the audio session: the audio device may run.
    func audioSessionDidActivate() { phone?.media.audioSessionActive(true) }

    func audioSessionDidDeactivate() { phone?.media.audioSessionActive(false) }

    /// The system lost its state: every call goes, and the audio with them. No deactivation of the session may follow.
    func providerDidReset() {
        for call in phone?.calls ?? [] { try? call.hangUp() }
        phone?.media.systemReset()
    }

    private func id(_ uuid: UUID) -> UInt64? { entries.first { $0.value.uuid == uuid }?.key }
    private func call(_ uuid: UUID) -> Call? { id(uuid).flatMap { entries[$0]?.call } }

    // MARK: From the phone

    private func observe(generation: Int) {
        guard generation == self.generation else { return }
        let weakSelf = WeakController(self)
        withObservationTracking {
            sync()
        } onChange: {
            Task { @MainActor in weakSelf.value?.observe(generation: generation) }
        }
    }

    private func sync() {
        for call in phone?.calls ?? [] where entries[call.id] == nil { adopt(call) }
        for (id, var entry) in entries {
            switch entry.call.state {
            case .calling, .incoming: break
            case .ringing: startedConnecting(&entry)
            case .active:
                if entry.call.direction == .incoming, !entry.answerKnownToSystem {
                    // The app answered (`Call.answer`) without the system: asked to answer, the system activates the audio
                    // session (CXAnswerCallAction; its provider delegate action is then fulfilled by `perform`).
                    entry.answerKnownToSystem = true
                    let (uuid, provider) = (entry.uuid, provider)
                    Task { try? await provider.requestAnswer(uuid: uuid) }
                }
                if entry.call.direction == .outgoing {
                    startedConnecting(&entry)
                    if !entry.connected {
                        entry.connected = true
                        provider.reportConnected(uuid: entry.uuid)
                    }
                }
            case .ended(let end):
                entries[id] = nil
                if !entry.endedBySystem { provider.reportEnded(uuid: entry.uuid, reason: Self.reason(of: end)) }
                continue
            }
            entries[id] = entry
        }
    }

    private func adopt(_ call: Call) {
        if call.direction == .incoming, let uuid = expected[call.sipCallID] {
            adopt(call: call, uuid: uuid)
            return
        }
        let entry = Entry(call: call, uuid: UUID())
        entries[call.id] = entry
        let (uuid, handle, video, provider) = (entry.uuid, Self.userPart(of: call.remote), call.hasVideo, provider)
        switch call.direction {
        case .incoming:
            Task {
                do { try await provider.reportIncoming(uuid: uuid, handle: handle, hasVideo: video) } catch {
                    // The system refuses it (do not disturb, say): the caller hears a decline.
                    try? call.decline()
                }
            }
        case .outgoing:
            Task { try? await provider.requestStart(uuid: uuid, handle: handle, hasVideo: video) }
        }
    }

    private func startedConnecting(_ entry: inout Entry) {
        guard !entry.startedConnecting, entry.call.direction == .outgoing else { return }
        entry.startedConnecting = true
        provider.reportStartedConnecting(uuid: entry.uuid)
    }

    static func reason(of end: CallEnd) -> SystemEndReason {
        switch end.kind {
        case .remoteHangup: .remoteEnded
        case .missed: .unanswered
        default: .failed
        }
    }

    /// "sip:1002@host;x=y" and "1002" are both 1002.
    static func userPart(of remote: String) -> String {
        var text = Substring(remote)
        if text.hasPrefix("sip:") { text = text.dropFirst(4) }
        if text.hasPrefix("sips:") { text = text.dropFirst(5) }
        return String(text.prefix { $0 != "@" && $0 != ";" })
    }
}

private final class WeakController: @unchecked Sendable {
    weak var value: SystemCallController?
    init(_ value: SystemCallController) { self.value = value }
}

#if targetEnvironment(simulator)
/// A system call screen that is not there: every report is accepted and shown to no one.
@MainActor private final class SilentCallProvider: CallProviding {
    func reportIncoming(uuid: UUID, handle: String, hasVideo: Bool) async throws {}
    func requestStart(uuid: UUID, handle: String, hasVideo: Bool) async throws {}
    func requestAnswer(uuid: UUID) async throws {}
    func reportStartedConnecting(uuid: UUID) {}
    func reportConnected(uuid: UUID) {}
    func reportEnded(uuid: UUID, reason: SystemEndReason) {}
}
#endif
#endif
