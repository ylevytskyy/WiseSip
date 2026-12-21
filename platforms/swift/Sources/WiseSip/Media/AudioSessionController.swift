#if os(iOS)
import AVFoundation
#endif
import Foundation

/// What the controller does to `AudioIO` (through the media controller's runner).
struct AudioControl {
    var pause: @MainActor () -> Void
    var resume: @MainActor () -> Void
    var restart: @MainActor () -> Void
    /// Runs the body once nothing of the device is starting, running or closing. It does not keep the runner alive.
    var whenIdle: @MainActor (@escaping @MainActor () -> Void) -> Void

    @MainActor init(_ runner: MediaController.Runner) {
        pause = { runner.pause() }
        resume = { runner.resume() }
        restart = {
            runner.pause()
            runner.resume()
        }
        whenIdle = { [executor = runner.executor] in executor.whenIdle($0) }
    }
}

/// One user's part in the process's audio session (`SessionOwner`): play-and-record with Bluetooth, voice chat for an audio
/// call and video chat for a video call, configured when the call is created; a use of the session from when the call
/// becomes active until it has ended and its audio has stopped, also when the user is released before that. The last use
/// of all users deactivates the session (telling other apps). An interruption stops the devices and its end ("should resume") starts them
/// again; a route change restarts them on the new route. With `ownsActivation == false` (CallKit activates the
/// session) it configures and neither activates nor deactivates. A refusal by the session leaves the call up.
@MainActor final class AudioSessionController {
    var ownsActivation = true

    private let owner: SessionOwner
    private let audio: AudioControl
    private let observers: Observers
    private var inCall = false
    /// The use of the active call (nil when CallKit activates the session), and the one from the system's activation on.
    private var callUse: Int?
    private var systemUse: Int?
    /// The active call, whose settings the owner knows.
    private var call: Int?
    /// The video flag the session is configured for; nil when it is not configured for a call.
    private var configuredForVideo: Bool?

    init(owner: SessionOwner, notifications: NotificationCenter = .default, audio: AudioControl) {
        self.owner = owner
        self.audio = audio
        observers = Observers(center: notifications)
        #if os(iOS)
        observeSystem(observers)
        #endif
    }

    /// A call exists (ringing or dialling): category and mode are set now, before the system activates the
    /// session (CallKit does so at its own time, possibly before the call is active). Does nothing when the
    /// session is already configured for this kind of call.
    func prepare(video: Bool) {
        guard configuredForVideo != video else { return }
        configuredForVideo = video
        owner.configure(video: video)
        if let call { owner.change(call, video: video) }
    }

    /// A call became active (and none was before: a second one beside it changes only the kind, by `prepare`).
    func callBecameActive(video: Bool, speaker: Bool) {
        inCall = true
        if owner.isVideo != video { configuredForVideo = nil }  // another call's kind may have replaced this one's
        prepare(video: video)
        if ownsActivation { callUse = owner.begin(activating: true) }
        call = owner.callStarted(SessionOwner.Settings(video: video, speaker: speaker))
    }

    /// The last call ended; its audio may still be starting or stopping.
    func callEnded() {
        configuredForVideo = nil
        owner.callEnded(call)
        call = nil
        guard inCall else { return }
        inCall = false
        Self.end([callUse], owner, audio.whenIdle, deactivating: ownsActivation)
        callUse = nil
    }

    /// CallKit activated (or deactivated) the session.
    func systemActivation(_ on: Bool) {
        if on {
            if systemUse == nil { systemUse = owner.begin(activating: false) }
            return
        }
        owner.systemDeactivated()
        endSystemUse()
    }

    /// The system's use is over, whether or not the system has deactivated the session.
    func endSystemUse() {
        Self.end([systemUse], owner, audio.whenIdle, deactivating: false)
        systemUse = nil
    }

    deinit {
        // Released during a use: it ends when nothing of the audio is under way. Only what is needed for that is kept.
        let (uses, owner, whenIdle, deactivating) = ([callUse, systemUse], owner, audio.whenIdle, ownsActivation)
        let call = call
        guard call != nil || uses.contains(where: { $0 != nil }) else { return }
        Task { @MainActor in
            owner.callEnded(call)
            Self.end(uses, owner, whenIdle, deactivating: deactivating)
        }
    }

    private static func end(
        _ uses: [Int?], _ owner: SessionOwner, _ whenIdle: @MainActor (@escaping @MainActor () -> Void) -> Void,
        deactivating: Bool
    ) {
        let uses = uses.compactMap { $0 }
        guard !uses.isEmpty else { return }
        whenIdle { for use in uses { owner.end(use, deactivating: deactivating) } }
    }

    func setSpeaker(_ on: Bool) {
        if let call { owner.change(call, speaker: on) }
    }

    func interruptionBegan() {
        guard inCall else { return }
        audio.pause()
    }

    func interruptionEnded(shouldResume: Bool) {
        guard inCall, shouldResume else { return }
        if ownsActivation, let callUse { owner.activate(for: callUse) }
        audio.resume()
    }

    /// An audio device came or went.
    func routeChanged() {
        guard inCall else { return }
        audio.restart()
    }

    /// The notification tokens; they go when the controller does.
    final class Observers: @unchecked Sendable {
        private let center: NotificationCenter
        private var tokens: [any NSObjectProtocol] = []

        init(center: NotificationCenter) { self.center = center }

        func add(_ name: Notification.Name, _ handle: @escaping @Sendable ([AnyHashable: Any]) -> Void) {
            let token = center.addObserver(forName: name, object: nil, queue: .main) { handle($0.userInfo ?? [:]) }
            tokens.append(token)
        }

        deinit { for token in tokens { center.removeObserver(token) } }
    }
}

#if os(iOS)
/// The calls `AudioSessionController` makes on `AVAudioSession` (a test gives it a fake).
protocol AudioSessioning: AnyObject, Sendable {
    func configure(
        category: AVAudioSession.Category, mode: AVAudioSession.Mode, options: AVAudioSession.CategoryOptions) throws
    func setActive(_ active: Bool, options: AVAudioSession.SetActiveOptions) throws
    /// Routes the output to the speaker (`true`) or leaves it to the session's own choice (`false`).
    func overrideSpeaker(_ on: Bool) throws
}

/// The app's shared audio session.
final class SystemAudioSession: AudioSessioning {
    private var session: AVAudioSession { AVAudioSession.sharedInstance() }

    func configure(
        category: AVAudioSession.Category, mode: AVAudioSession.Mode, options: AVAudioSession.CategoryOptions
    ) throws {
        guard DeviceHooks.mayOpen("audio session (SystemAudioSession)") else { throw DeviceHooks.Refused(what: "audio session (SystemAudioSession)") }
        try session.setCategory(category, mode: mode, options: options)
    }

    func setActive(_ active: Bool, options: AVAudioSession.SetActiveOptions) throws {
        guard DeviceHooks.mayOpen("audio session (SystemAudioSession)") else { throw DeviceHooks.Refused(what: "audio session (SystemAudioSession)") }
        try session.setActive(active, options: options)
    }

    func overrideSpeaker(_ on: Bool) throws {
        guard DeviceHooks.mayOpen("audio session (SystemAudioSession)") else { throw DeviceHooks.Refused(what: "audio session (SystemAudioSession)") }
        try session.overrideOutputAudioPort(on ? .speaker : .none)
    }
}

/// Carries out `SessionDriving` on an `AVAudioSession`.
final class SystemSessionDriver: SessionDriving {
    private let session: any AudioSessioning
    init(_ session: any AudioSessioning) { self.session = session }

    func configure(video: Bool) throws {
        try session.configure(
            category: .playAndRecord, mode: video ? .videoChat : .voiceChat, options: [.allowBluetoothHFP])
    }
    func activate() throws { try session.setActive(true, options: []) }
    func deactivate() throws { try session.setActive(false, options: [.notifyOthersOnDeactivation]) }
    func overrideSpeaker(_ on: Bool) throws { try session.overrideSpeaker(on) }
}

extension SessionOwner {
    /// The owner of the process's one audio session.
    nonisolated static let system = SessionOwner(SystemAudioSession())

    nonisolated convenience init(_ session: any AudioSessioning) { self.init(SystemSessionDriver(session)) }
}

extension AudioSessionController {
    /// Takes the system's interruptions and route changes.
    private func observeSystem(_ observers: Observers) {
        observers.add(AVAudioSession.interruptionNotification) { [weak self] info in
            let raw = (info[AVAudioSessionInterruptionTypeKey] as? NSNumber)?.uintValue
            let options = (info[AVAudioSessionInterruptionOptionKey] as? NSNumber)?.uintValue ?? 0
            guard let raw, let type = AVAudioSession.InterruptionType(rawValue: raw) else { return }
            let resume = AVAudioSession.InterruptionOptions(rawValue: options).contains(.shouldResume)
            MainActor.assumeIsolated {
                switch type {
                case .began: self?.interruptionBegan()
                case .ended: self?.interruptionEnded(shouldResume: resume)
                @unknown default: break
                }
            }
        }
        observers.add(AVAudioSession.routeChangeNotification) { [weak self] info in
            let raw = (info[AVAudioSessionRouteChangeReasonKey] as? NSNumber)?.uintValue
            guard let raw, let reason = AVAudioSession.RouteChangeReason(rawValue: raw) else { return }
            // Our own category change and speaker override also report a route change; they need no restart.
            switch reason {
            case .newDeviceAvailable, .oldDeviceUnavailable: MainActor.assumeIsolated { self?.routeChanged() }
            default: break
            }
        }
    }
}
#endif
