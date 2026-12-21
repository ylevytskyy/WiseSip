import Foundation
import SwiftData

public enum DeliveryState: String, Sendable { case sending, sent, delivered, failed }
public enum CallDirection: String, Sendable { case incoming, outgoing, missed }

/// One account of the app. The password is never stored here (see `SecretStore`).
@Model public final class AccountProfile {
    public var user: String
    public var domain: String
    public var port: UInt16
    public var transportRaw: String
    public var caFileName: String?
    public var registers: Bool
    public var profileName: String

    public init(user: String, domain: String, port: UInt16, transportRaw: String, caFileName: String? = nil,
                registers: Bool = true, profileName: String = "") {
        self.user = user
        self.domain = domain
        self.port = port
        self.transportRaw = transportRaw
        self.caFileName = caFileName
        self.registers = registers
        self.profileName = profileName
    }
}

/// The conversation of one account with one peer.
@Model public final class Chat {
    public var accountUser: String
    public var peer: String
    public var lastActivity: Date
    public var unread: Int
    /// The person's name as the user of the account typed it; nil when there is none.
    public var name: String?
    @Relationship(deleteRule: .cascade) public var messages: [ChatMessage] = []

    public init(accountUser: String, peer: String, lastActivity: Date = Date(), unread: Int = 0) {
        self.accountUser = accountUser
        self.peer = peer
        self.lastActivity = lastActivity
        self.unread = unread
    }

    /// How the app shows the peer: by name, else by number.
    public var title: String {
        let name = name?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return name.isEmpty ? peer : name
    }
}

@Model public final class ChatMessage {
    public var localID: UUID
    public var coreID: UInt64?
    public var outgoing: Bool
    public var text: String
    public var date: Date
    public var stateRaw: String
    public var failureReason: String?
    public var encrypted: Bool
    public var isSystem: Bool
    /// How many undecryptable events a system row stands for (1 for every other row); its `date` is the last one's.
    public var repeatCount: Int = 1

    public init(localID: UUID = UUID(), coreID: UInt64? = nil, outgoing: Bool, text: String, date: Date = Date(),
                state: DeliveryState, failureReason: String? = nil, encrypted: Bool = true, isSystem: Bool = false) {
        self.localID = localID
        self.coreID = coreID
        self.outgoing = outgoing
        self.text = text
        self.date = date
        self.stateRaw = state.rawValue
        self.failureReason = failureReason
        self.encrypted = encrypted
        self.isSystem = isSystem
    }

    /// An unknown stored value reads as `.failed`, never as a success.
    public var state: DeliveryState {
        get { DeliveryState(rawValue: stateRaw) ?? .failed }
        set { stateRaw = newValue.rawValue }
    }
}

@Model public final class CallRecord {
    public var accountUser: String
    public var peer: String
    public var directionRaw: String
    public var video: Bool
    public var start: Date
    public var duration: TimeInterval

    public init(accountUser: String, peer: String, direction: CallDirection, video: Bool, start: Date,
                duration: TimeInterval) {
        self.accountUser = accountUser
        self.peer = peer
        self.directionRaw = direction.rawValue
        self.video = video
        self.start = start
        self.duration = duration
    }

    /// How the call log shows the peer: by the name in `chats` under the same account, else by number.
    public func title(in chats: [Chat]) -> String {
        chats.first { $0.accountUser == accountUser && $0.peer == peer }?.title ?? peer
    }

    /// An unknown stored value reads as `.missed`.
    public var direction: CallDirection {
        get { CallDirection(rawValue: directionRaw) ?? .missed }
        set { directionRaw = newValue.rawValue }
    }
}
