import Foundation
import WiseSip

/// `user@domain` of an account.
public typealias AccountKey = String

public enum CallPhase: Equatable, Sendable { case dialing, ringingOut, incoming, active }

public enum CallAction: Equatable, Sendable { case answer, decline, hold, resume, split, hangUp }

/// One account's call, as the call list shows it.
public struct CallRow: Identifiable, Equatable, Sendable {
    public var id: AccountKey
    public var accountLabel: String
    public var peer: String
    public var direction: CallRecord.Direction
    public var phase: CallPhase
    public var mode: Accounts.Mode
    public var remoteHeld: Bool
    public var video: Bool
    public var answeredAt: Date?

    public init(
        id: AccountKey, accountLabel: String, peer: String, direction: CallRecord.Direction,
        phase: CallPhase, mode: Accounts.Mode, remoteHeld: Bool, video: Bool, answeredAt: Date?
    ) {
        self.id = id
        self.accountLabel = accountLabel
        self.peer = peer
        self.direction = direction
        self.phase = phase
        self.mode = mode
        self.remoteHeld = remoteHeld
        self.video = video
        self.answeredAt = answeredAt
    }
}

/// The calls of all accounts, one row per account with a call, in first-seen order.
public struct CallBoard: Equatable, Sendable {
    public private(set) var rows: [CallRow] = []

    public init() {}

    /// Sets the row of an account; `nil` removes it.
    public mutating func set(_ row: CallRow?, for key: AccountKey) {
        let index = rows.firstIndex { $0.id == key }
        switch (row, index) {
        case (let row?, let index?): rows[index] = row
        case (let row?, nil): rows.append(row)
        case (nil, let index?): rows.remove(at: index)
        case (nil, nil): break
        }
    }

    /// The private row, else the first merged one, else the first.
    public var focus: CallRow? {
        rows.first { $0.mode == .private } ?? rows.first { $0.mode == .merged } ?? rows.first
    }

    public func actions(for key: AccountKey) -> [CallAction] {
        guard let row = rows.first(where: { $0.id == key }) else { return [] }
        switch row.phase {
        case .incoming: return [.answer, .decline]
        case .dialing, .ringingOut: return [.hangUp]
        case .active:
            switch row.mode {
            case .private: return [.hold, .hangUp]
            case .held: return [.resume, .hangUp]
            case .merged: return [.split, .hangUp]
            case .idle: return [.hangUp]
            }
        }
    }

    /// The active calls, when there are at least two.
    public var mergeable: [AccountKey] {
        let active = rows.filter { $0.phase == .active }
        return active.count >= 2 ? active.map(\.id) : []
    }

    public var canMerge: Bool {
        let keys = Set(mergeable)
        return !keys.isEmpty && !rows.filter { keys.contains($0.id) }.allSatisfy { $0.mode == .merged }
    }
}
