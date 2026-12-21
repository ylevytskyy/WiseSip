
public enum RegistrationState: Equatable, Sendable {
    case idle
    case registering
    case registered(expires: Int)
    case failed(String)
}

public enum CallState: Equatable, Sendable {
    case idle
    case dialing(target: String)
    case ringingOut
    case incoming(from: String, video: Bool)
    case active(video: Bool, held: Bool, remoteHeld: Bool)
}

/// What the UI shows about the registration and the call, reduced from `PhoneEvent`s.
public struct PhoneStatus: Equatable, Sendable {
    public var registration: RegistrationState = .idle
    public var call: CallState = .idle
    /// One line on why the last call ended; cleared when the next call starts.
    public var lastEnded: String?

    public init() {}

    public mutating func apply(_ event: PhoneEvent) {
        switch event {
        case .registered(let expires):
            registration = .registered(expires: expires)
        case .registrationFailed(let status, let reason):
            registration = .failed(status.map { "\(reason) (\($0))" } ?? reason)
        case .registrationLost(let reason):
            registration = .failed(reason)
        case .stopped:
            if case .failed = registration {} else { registration = .idle }
            call = .idle
        case .calling(let target, _):
            call = .dialing(target: target)
            lastEnded = nil
        case .ringing:
            if case .dialing = call { call = .ringingOut }
        case .incoming(let from, let video):
            call = .incoming(from: from, video: video)
            lastEnded = nil
        case .answered(let video):
            call = .active(video: video, held: false, remoteHeld: false)
        case .held: updateActive { $0.held = true }
        case .resumed: updateActive { $0.held = false }
        case .remoteHold: updateActive { $0.remoteHeld = true }
        case .remoteResume: updateActive { $0.remoteHeld = false }
        case .holdFailed, .unknown:
            break
        case .cancelled(let from):
            call = .idle
            lastEnded = "Missed call from \(from)"
        case .failed(let status, let reason):
            call = .idle
            lastEnded = "Call failed: " + (status.map { "\(reason) (\($0))" } ?? reason)
        case .ended(let reason, let report):
            call = .idle
            switch reason {
            case .localHangUp: lastEnded = "Call ended: you hung up (\(report))"
            case .remoteHangUp: lastEnded = "Call ended: the far end hung up (\(report))"
            case .other: lastEnded = "Call ended: \(report)"
            }
        }
    }

    /// We declined the call that rings. The Core tells nothing more of a call it refused, so
    /// the status is settled here.
    public mutating func declined() {
        guard case .incoming(let from, _) = call else { return }
        call = .idle
        lastEnded = "Declined the call from \(from)"
    }

    private mutating func updateActive(_ change: (inout (video: Bool, held: Bool, remoteHeld: Bool)) -> Void) {
        guard case .active(let video, let held, let remoteHeld) = call else { return }
        var v = (video: video, held: held, remoteHeld: remoteHeld)
        change(&v)
        call = .active(video: v.video, held: v.held, remoteHeld: v.remoteHeld)
    }
}

extension PhoneEvent {
    /// One line for the event log.
    public var logLine: String {
        switch self {
        case .registered(let e): "registered, expires in \(e) s"
        case .registrationFailed(let s, let r): "registration failed: \(r)" + (s.map { " (\($0))" } ?? "")
        case .registrationLost(let r): "registration lost: \(r)"
        case .calling(let t, let v): "calling \(t)" + (v ? " (video)" : "")
        case .ringing: "ringing at the far end"
        case .incoming(let f, let v): "incoming call from \(f)" + (v ? " (video)" : "")
        case .answered(let v): "call answered" + (v ? " (video)" : "")
        case .held: "call on hold"
        case .resumed: "call resumed"
        case .remoteHold: "the far end holds the call"
        case .remoteResume: "the far end resumed the call"
        case .holdFailed(let s): "hold or resume refused (\(s))"
        case .cancelled(let f): "call from \(f) cancelled"
        case .failed(let s, let r): "call failed: \(r)" + (s.map { " (\($0))" } ?? "")
        case .ended(let r, let rep): "call ended (\(r)): \(rep)"
        case .stopped: "stopped"
        case .unknown(let k, let s, let t): "unknown event \(k) status \(s) \(t)"
        }
    }
}
