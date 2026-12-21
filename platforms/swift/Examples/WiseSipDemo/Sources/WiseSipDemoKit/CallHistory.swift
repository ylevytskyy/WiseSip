import Foundation

/// One finished call of this session.
public struct CallRecord: Equatable, Sendable, Identifiable {
    public enum Direction: Equatable, Sendable {
        case outgoing
        case incoming
    }

    public enum Outcome: Equatable, Sendable {
        case answered(duration: TimeInterval)
        /// The caller gave up before we answered.
        case missed
        /// We refused the call.
        case declined
        /// We gave up before the far end answered.
        case cancelled
        case failed(String)
    }

    public let id: Int
    /// The dialled target or the caller's From value, as the Core gave it.
    public let peer: String
    public let direction: Direction
    public let video: Bool
    public let startedAt: Date
    public let outcome: Outcome
}

/// The call that runs now, for the UI's name, direction and clock.
public struct CurrentCall: Equatable, Sendable {
    public var peer: String
    public var direction: CallRecord.Direction
    public var video: Bool
    public var startedAt: Date
    public var answeredAt: Date?
}

/// The calls of this session, newest first, reduced from `PhoneEvent`s. Nothing is stored.
public struct CallHistory: Equatable, Sendable {
    public private(set) var records: [CallRecord] = []
    public private(set) var current: CurrentCall?
    private var nextId = 0
    private var gaveUp = false

    public init() {}

    public var missedCount: Int { records.filter { $0.outcome == .missed }.count }

    public mutating func apply(_ event: PhoneEvent, at now: Date) {
        switch event {
        case .calling(let target, let video):
            current = CurrentCall(peer: target, direction: .outgoing, video: video, startedAt: now)
            gaveUp = false
        case .incoming(let from, let video):
            current = CurrentCall(peer: from, direction: .incoming, video: video, startedAt: now)
            gaveUp = false
        case .answered(let video):
            current?.video = video
            current?.answeredAt = now
        case .cancelled:
            close(.missed, at: now)
        case .failed(let status, let reason):
            close(gaveUp ? .cancelled : .failed(status.map { "\(reason) (\($0))" } ?? reason), at: now)
        case .ended, .stopped:
            close(nil, at: now)
        default:
            break
        }
    }

    /// We declined the call that rings; the Core says nothing more of it.
    public mutating func declined() {
        guard let c = current, c.direction == .incoming, c.answeredAt == nil else { return }
        close(.declined, at: c.startedAt)
    }

    /// We asked to hang up; if the call was still ringing out, its failure is our own cancel.
    public mutating func hangUpRequested() {
        if let c = current, c.direction == .outgoing, c.answeredAt == nil { gaveUp = true }
    }

    /// Takes in records of another history (newest first, as `records` holds them): each gets an id of this
    /// history, so records of several accounts can be listed together; the newest of them comes first.
    public mutating func merge(_ others: [CallRecord]) {
        for record in others.reversed() {
            records.insert(
                CallRecord(
                    id: nextId, peer: record.peer, direction: record.direction, video: record.video,
                    startedAt: record.startedAt, outcome: record.outcome),
                at: 0)
            nextId += 1
        }
        if records.count > 50 { records.removeLast(records.count - 50) }
    }

    public mutating func clear() {
        records = []
    }

    /// `outcome` nil: answered if it was, else nothing to record.
    private mutating func close(_ outcome: CallRecord.Outcome?, at now: Date) {
        guard let c = current else { return }
        current = nil
        gaveUp = false
        let result: CallRecord.Outcome
        if let answered = c.answeredAt {
            result = .answered(duration: max(0, now.timeIntervalSince(answered)))
        } else if let outcome {
            result = outcome
        } else {
            return
        }
        records.insert(
            CallRecord(
                id: nextId, peer: c.peer, direction: c.direction, video: c.video, startedAt: c.startedAt,
                outcome: result),
            at: 0)
        nextId += 1
        if records.count > 50 { records.removeLast(records.count - 50) }
    }
}

/// What a line of the event log is about; the UI gives each its icon and colour.
public enum LogKind: Equatable, Sendable {
    case info
    case registration
    case call
    case hold
    case warning
    case error
}

extension PhoneEvent {
    public var logKind: LogKind {
        switch self {
        case .registered, .stopped: .registration
        case .registrationFailed, .registrationLost, .failed, .holdFailed: .error
        case .calling, .ringing, .incoming, .answered, .ended: .call
        case .held, .resumed, .remoteHold, .remoteResume: .hold
        case .cancelled: .warning
        case .unknown: .info
        }
    }
}
