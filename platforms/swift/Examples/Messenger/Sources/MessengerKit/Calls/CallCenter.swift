import Foundation
import Observation
import SwiftData

/// What the call centre asks of the SDK. The live adapter is `LiveCalls`; the views get the SDK's `Call` from it.
@MainActor public protocol CallControlling: AnyObject {
    func dial(from user: String, to peer: String, video: Bool) async throws -> CallHandleID
    func answer(_ id: CallHandleID, video: Bool) throws
    func hangUp(_ id: CallHandleID) throws
    /// What the adapter knows of a call now (nil for an unknown call).
    func details(of id: CallHandleID) -> CallDetails?
    /// The call has ended and no screen shows it any more: the adapter may drop it. Called once for each ended call.
    func release(_ id: CallHandleID)
}

public struct CallDetails: Equatable, Sendable {
    public let peer: String
    public let video: Bool
    public init(peer: String, video: Bool) {
        self.peer = peer
        self.video = video
    }
}

public enum CallCenterError: Error, Equatable {
    /// A call is already on the screen: the app handles one call at a time.
    case busy
}

/// The one writer of `CallRecord`, and the owner of which call rings and which is on the screen.
@MainActor @Observable public final class CallCenter {
    private struct Tracked {
        var user: String
        var peer: String
        var incoming: Bool
        var video: Bool
        var began: Date
        var activeSince: Date?
    }

    /// The incoming call that rings (the app's own `IncomingCallView` shows it).
    public private(set) var ringing: CallHandleID?
    /// The call on the call screen: dialled, or answered, until it ends.
    public private(set) var active: CallHandleID?
    /// The call that has just ended on the call screen, kept there so its reason can be read: for `endedHold` seconds, until
    /// the user closes it or until another call needs the screen. A call that only rang is not kept.
    public private(set) var ended: CallHandleID?
    /// How long an ended call stays on the screen, in seconds (user, 2026-12-14).
    @ObservationIgnored public var endedHold: TimeInterval = 3

    @ObservationIgnored private let calls: CallControlling
    @ObservationIgnored private let context: ModelContext
    @ObservationIgnored private let clock: () -> Date
    @ObservationIgnored private let after: (TimeInterval, @escaping @MainActor () -> Void) -> Void
    /// What is known of the call in `ended`.
    @ObservationIgnored private var endedCall: Tracked?
    /// The call whose window the user closed: its end is not shown.
    @ObservationIgnored private var closed: CallHandleID?
    @ObservationIgnored private var tracked: [CallHandleID: Tracked] = [:]
    /// Incoming calls in the order they came, so the oldest waiting one rings first.
    @ObservationIgnored private var arrivals: [CallHandleID] = []
    /// Calls that have ended, so an event that comes after the end (or after `dial` returns) starts nothing.
    @ObservationIgnored private var finished: Set<CallHandleID> = []
    @ObservationIgnored private var finishedOrder: [CallHandleID] = []
    /// How many ended calls are remembered (handles are unique within a run, so only late events need it).
    static let finishedLimit = 64
    var finishedCount: Int { finished.count }

    /// `after` runs an action once, that many seconds later.
    public init(calls: CallControlling, context: ModelContext, clock: @escaping () -> Date,
                after: @escaping (TimeInterval, @escaping @MainActor () -> Void) -> Void = { seconds, action in
                    Task { @MainActor in
                        try? await Task.sleep(for: .seconds(seconds))
                        action()
                    }
                }) {
        self.calls = calls
        self.context = context
        self.clock = clock
        self.after = after
    }

    // MARK: Events

    public func handle(_ event: AppEvent) {
        switch event {
        case let .incoming(user, id):
            guard tracked[id] == nil, !finished.contains(id) else { return }
            var call = Tracked(user: user, peer: "", incoming: true, video: false, began: clock())
            refresh(&call, id)
            tracked[id] = call
            arrivals.append(id)
            // One call at a time: during a call the new one waits, tracked but not shown.
            if ringing == nil, active == nil { ringing = id }
            yieldToShownCall()
        case let .callChanged(user, id, phase):
            changed(user: user, id, phase)
        default:
            break
        }
    }

    private func changed(user: String, _ id: CallHandleID, _ phase: CallPhase) {
        if case .ended = phase {
            end(id)
            return
        }
        guard !finished.contains(id) else { return }
        // A call that was not announced as incoming is one this app dialled.
        var call = tracked[id] ?? Tracked(user: user, peer: "", incoming: false, video: false, began: clock())
        refresh(&call, id)
        switch phase {
        case .ringing:
            // An incoming call stays ringing; the far end ringing is an outgoing call on the screen.
            if !call.incoming, active == nil { active = id }
        case .connecting:
            if ringing == id { ringing = nil }
            if active == nil || active == id { active = id }
        case .active:
            if ringing == id { ringing = nil }
            if active == nil || active == id { active = id }
            if call.activeSince == nil { call.activeSince = clock() }
        case .ended:
            break
        }
        tracked[id] = call
        yieldToShownCall()
    }

    private func refresh(_ call: inout Tracked, _ id: CallHandleID) {
        guard let details = calls.details(of: id) else { return }
        call.peer = details.peer
        call.video = details.video
    }

    private func end(_ id: CallHandleID) {
        if ended == id { return }
        let wasOnScreen = active == id && closed != id
        if closed == id { closed = nil }
        if ringing == id { ringing = nil }
        if active == id { active = nil }
        arrivals.removeAll { $0 == id }
        if finished.insert(id).inserted {
            finishedOrder.append(id)
            if finishedOrder.count > Self.finishedLimit { finished.remove(finishedOrder.removeFirst()) }
        }
        guard let call = tracked.removeValue(forKey: id) else { return calls.release(id) }
        let now = clock()
        let direction: CallDirection = call.incoming ? (call.activeSince == nil ? .missed : .incoming) : .outgoing
        context.insert(CallRecord(
            accountUser: call.user, peer: call.peer, direction: direction, video: call.video,
            start: call.activeSince ?? call.began, duration: call.activeSince.map { max(0, now.timeIntervalSince($0)) } ?? 0))
        try? context.save()
        if ringing == nil, active == nil { ringing = nextRinging() }
        guard wasOnScreen, ringing == nil else { return calls.release(id) }
        ended = id
        endedCall = call
        after(endedHold) { [weak self] in
            if self?.ended == id { self?.dismissEnded() }
        }
    }

    /// A call that rings or is active has the screen: the ended one leaves it.
    private func yieldToShownCall() {
        if active != nil || ringing != nil { dismissEnded() }
    }

    /// The oldest incoming call that still waits, when the screen is free.
    private func nextRinging() -> CallHandleID? {
        arrivals.first { tracked[$0]?.activeSince == nil }
    }

    // MARK: Commands

    /// Dials `peer` from `user`. The call is on the screen at once (`active`).
    public func call(_ peer: String, from user: String, video: Bool) async throws {
        guard active == nil else { throw CallCenterError.busy }
        // A call that rings waits until this one is over.
        ringing = nil
        let id: CallHandleID
        do { id = try await calls.dial(from: user, to: peer, video: video) } catch {
            // No call was made: the waiting call rings again.
            if ringing == nil, active == nil { ringing = nextRinging() }
            throw error
        }
        guard !finished.contains(id) else {
            // It ended before its dial returned: the waiting call rings again.
            if ringing == nil, active == nil { ringing = nextRinging() }
            return yieldToShownCall()
        }
        var call = tracked[id] ?? Tracked(user: user, peer: peer, incoming: false, video: video, began: clock())
        refresh(&call, id)
        tracked[id] = call
        if active == nil || active == id { active = id }
        yieldToShownCall()
    }

    /// "Call back" of a record: the same account, the same peer, the same kind.
    public func callBack(_ record: CallRecord) async throws {
        try await call(record.peer, from: record.accountUser, video: record.video)
    }

    public func answer(_ id: CallHandleID, video: Bool) throws {
        guard active == nil || active == id else { throw CallCenterError.busy }
        try calls.answer(id, video: video)
        if ringing == id { ringing = nil }
        active = id
    }

    public func hangUp(_ id: CallHandleID) throws { try calls.hangUp(id) }

    /// The call on the screen: the active one, else the one that rings, else the one that has just ended.
    public var shown: CallHandleID? { active ?? ringing ?? ended }

    /// Ends the call on the screen: hangs up an active call, declines a ringing one (the adapter declines a call that still rings).
    public func hangUpShown() throws {
        if let id = active ?? ringing { try calls.hangUp(id) }
    }

    /// Takes the ended call off the screen (its Close button, or its time is up).
    public func dismissEnded() {
        guard let id = ended else { return }
        ended = nil
        endedCall = nil
        calls.release(id)
    }

    /// The user closed the window of the call on the screen: hangs the call up, and its end is not shown.
    public func closeShown() {
        dismissEnded()
        guard let id = active ?? ringing else { return }
        closed = id
        try? calls.hangUp(id)
    }

    // MARK: Display

    /// The name the account's user gave the far end of a call on the screen; nil when there is none.
    public func contactName(of id: CallHandleID) -> String? {
        guard let call = tracked[id] ?? (ended == id ? endedCall : nil) else { return nil }
        return ChatStore(context: context).name(user: call.user, peer: call.peer)
    }

    /// `1:05`, or `1:02:05` from an hour on.
    public static func durationText(_ seconds: TimeInterval) -> String {
        let total = max(0, Int(seconds))
        let (hours, minutes, rest) = (total / 3600, total % 3600 / 60, total % 60)
        return hours > 0 ? String(format: "%d:%02d:%02d", hours, minutes, rest) : String(format: "%d:%02d", minutes, rest)
    }
}
