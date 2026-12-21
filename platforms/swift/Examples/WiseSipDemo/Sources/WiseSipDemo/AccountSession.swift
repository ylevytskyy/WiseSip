import Foundation
import Observation
import WiseSip
import WiseSipDemoKit

/// One switched-on account: its phone (a leg of the app's `Accounts`), and what the app tells of it: the
/// registration and call status, the calls of this account, and the Bridge's mode of its call.
@MainActor
@Observable
final class AccountSession {
    /// The saved profile this account comes from; nil for a sign-in form that is not saved.
    let profileID: UUID?
    let account: Phone.Account
    let label: String
    let phone: Phone

    private(set) var status = PhoneStatus()
    private(set) var history = CallHistory()
    private(set) var registeredAt: Date?
    /// What the Bridge does with the audio of this account's call (`.idle` without an active call).
    private(set) var mode: Accounts.Mode = .idle

    /// Told every event after `status` and `history` took it.
    @ObservationIgnored var onEvent: ((PhoneEvent, AccountSession) -> Void)?
    /// Told after each read of the phone, whatever changed (status, mode, a call).
    @ObservationIgnored var onChange: ((AccountSession) -> Void)?
    /// The newest record id of `history` the app has merged into its list of all calls.
    @ObservationIgnored var mergedThrough = -1
    /// What the last `DEMO_ACCOUNT` line said.
    @ObservationIgnored var loggedRegistered: Bool?

    @ObservationIgnored private var followed: [FollowedCall] = []
    @ObservationIgnored private var lastRegistration: Phone.Registration?
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var ended = false
    @ObservationIgnored private var incomingTask: Task<Void, Never>?

    init(profileID: UUID?, label: String, account: Phone.Account, phone: Phone) {
        self.profileID = profileID
        self.label = label
        self.account = account
        self.phone = phone
    }

    /// `user@domain`, the key of this account's row on the call board.
    var key: AccountKey { accountKey(user: account.user, domain: account.domain) }

    var isRegistered: Bool { if case .registered = status.registration { true } else { false } }
    var hasCall: Bool { status.call != .idle }
    /// The call that rings, dials or runs.
    var currentCall: Call? { phone.activeCall ?? phone.incomingCall }

    /// The row of this account's call, nil without a call.
    var row: CallRow? {
        let phase: CallPhase
        var video = false
        var remoteHeld = false
        switch status.call {
        case .idle: return nil
        case .dialing: phase = .dialing
        case .ringingOut: phase = .ringingOut
        case .incoming(_, let v):
            phase = .incoming
            video = v
        case .active(let v, _, let r):
            phase = .active
            video = v
            remoteHeld = r
        }
        let current = history.current
        return CallRow(
            id: key, accountLabel: label, peer: current?.peer ?? currentCall?.remote ?? "?",
            direction: current?.direction ?? .outgoing, phase: phase, mode: mode, remoteHeld: remoteHeld,
            video: current?.video ?? video, answeredAt: current?.answeredAt)
    }

    /// Starts following the phone: its registration, every call it has and every call that rings.
    func start() {
        let phone = self.phone
        // A call that ends before the app has looked still gets its events: every incoming call is followed
        // from the moment it appears.
        incomingTask = Task { [weak self] in
            for await call in phone.incomingCalls { self?.follow(call) }
        }
        follow()
    }

    /// Stops following; nothing is told after this.
    func end() {
        ended = true
        generation += 1
        incomingTask?.cancel()
        incomingTask = nil
        followed = []
    }

    /// We declined the call that rings: the Core tells nothing more of it.
    func declined() {
        status.declined()
        history.declined()
    }

    func hangUpRequested() { history.hangUpRequested() }

    /// Tells the events of a call that is new to the app, and of every call it follows, from now on.
    func follow(_ call: Call) {
        guard !ended, !followed.contains(where: { $0.call === call }) else { return }
        followed.append(FollowedCall(call))
        follow()
    }

    /// Reads what `phone.registration`, the followed calls and the call's mode say, tells what changed since
    /// the last read, and asks to be called again when any of it changes. A change that comes while this runs
    /// makes the next call see it.
    private func follow() {
        guard !ended else { return }
        generation += 1
        let generation = self.generation
        let (events, mode) = withObservationTracking {
            reconcile()
        } onChange: { [weak self] in
            Task { @MainActor [weak self] in
                guard let self, self.generation == generation else { return }
                self.follow()
            }
        }
        for event in events {
            status.apply(event)
            history.apply(event, at: Date())
            switch event {
            case .registered: registeredAt = Date()
            case .stopped: registeredAt = nil
            default: break
            }
            onEvent?(event, self)
            if ended { return }
        }
        if self.mode != mode { self.mode = mode }
        onChange?(self)
    }

    private func reconcile() -> ([PhoneEvent], Accounts.Mode) {
        var events: [PhoneEvent] = []
        for call in phone.calls where !followed.contains(where: { $0.call === call }) {
            followed.append(FollowedCall(call))
        }
        let registration = phone.registration
        var stopped = false
        if registration != lastRegistration {
            lastRegistration = registration
            switch registration {
            case .registering: break
            case .registered(let expires): events.append(.registered(expires: expires))
            case .failed(let status, let reason): events.append(.registrationFailed(status: status, reason: reason))
            case .lost(let reason): events.append(.registrationLost(reason: reason))
            case .stopped: stopped = true
            }
        }
        for call in followed { events += call.events() }
        followed.removeAll { $0.finished }
        // The phone's stop is the last word: its calls ended before it.
        if stopped { events.append(.stopped) }
        let mode = currentCall?.mode ?? .idle
        return (events, mode)
    }
}

/// What the app has told of one call. `events()` says what is new since the last time.
@MainActor private final class FollowedCall {
    let call: Call
    /// The target as dialled; the Core's snapshots may spell it otherwise.
    private let dialled: String
    private var announced = false
    private var rang = false
    private var answered = false
    private var held = false
    private var remoteHeld = false
    private(set) var finished = false

    init(_ call: Call) {
        self.call = call
        dialled = call.remote
    }

    func events() -> [PhoneEvent] {
        // Every property is read, whatever the state: the observation follows what was read.
        let state = call.state, video = call.hasVideo, onHold = call.isOnHold, remoteOnHold = call.isRemoteOnHold
        let remote = call.remote
        var out: [PhoneEvent] = []
        if !announced {
            announced = true
            out.append(
                call.direction == .outgoing
                    ? .calling(target: dialled, video: video) : .incoming(from: remote, video: video))
        }
        switch state {
        case .calling, .incoming:
            break
        case .ringing:
            if !rang {
                rang = true
                out.append(.ringing)
            }
        case .active:
            if !answered {
                answered = true
                out.append(.answered(video: video))
            }
            if onHold != held {
                held = onHold
                out.append(onHold ? .held : .resumed)
            }
            if remoteOnHold != remoteHeld {
                remoteHeld = remoteOnHold
                out.append(remoteOnHold ? .remoteHold : .remoteResume)
            }
        case .ended(let end):
            finished = true
            // Seen from here the call may have been active and over before the app looked; only an answered
            // call has a report.
            if answered || !end.report.isEmpty {
                if !answered { out.append(.answered(video: video)) }
                let reason: EndReason =
                    switch end.kind {
                    case .localHangup, .phoneStopped: .localHangUp
                    case .remoteHangup: .remoteHangUp
                    default: .other
                    }
                out.append(.ended(reason: reason, report: end.report))
            } else if call.direction == .incoming {
                switch end.kind {
                case .localDeclined: break  // the app told its own decline
                case .cancelled, .missed: out.append(.cancelled(from: remote))
                default: out.append(.failed(status: end.sipStatus, reason: Self.reason(end)))
                }
            } else {
                out.append(.failed(status: end.sipStatus, reason: Self.reason(end)))
            }
        }
        return out
    }

    private static func reason(_ end: CallEnd) -> String { end.reason.isEmpty ? "\(end.kind)" : end.reason }
}
