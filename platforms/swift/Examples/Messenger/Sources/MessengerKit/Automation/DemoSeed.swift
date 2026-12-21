import Foundation
import SwiftData

/// Sample chats and calls for the screenshots (`--seed`): three peers, 1212 to 1214, with neutral first names and
/// everyday texts. It fills an empty store only; a store that holds a chat or a call is left as it is.
public enum DemoSeed {
    public struct Contact: Equatable, Sendable {
        public let peer: String
        public let name: String
    }

    public static let contacts: [Contact] = [
        Contact(peer: "1212", name: "Alex"),
        Contact(peer: "1213", name: "Sam"),
        Contact(peer: "1214", name: "Robin"),
    ]

    private struct Line {
        let outgoing: Bool
        let text: String
        /// Seconds before `now`.
        let ago: TimeInterval
    }

    private static let minute: TimeInterval = 60
    private static let hour: TimeInterval = 3600
    private static let day: TimeInterval = 24 * 3600

    private static func lines(for name: String) -> [Line] {
        switch name {
        case "Alex": [
            Line(outgoing: false, text: "Hi! Are we still on for lunch?", ago: 40 * minute),
            Line(outgoing: true, text: "Yes, see you at noon, Alex.", ago: 34 * minute),
            Line(outgoing: false, text: "Great, I will book a table.", ago: 25 * minute),
        ]
        case "Sam": [
            Line(outgoing: true, text: "Thanks for the photos, Sam!", ago: 1 * day + 3 * hour),
            Line(outgoing: false, text: "Any time. More to come.", ago: 1 * day + 2 * hour),
            Line(outgoing: false, text: "Did you get the last one?", ago: 1 * day + 1 * hour),
        ]
        default: [
            Line(outgoing: false, text: "Robin here. The meeting moved to Friday.", ago: 4 * day + 2 * hour),
            Line(outgoing: true, text: "Noted, Robin. Friday works.", ago: 4 * day + 1 * hour),
            Line(outgoing: false, text: "Perfect.", ago: 4 * day),
        ]
        }
    }

    private struct Call {
        let peer: String
        let direction: CallDirection
        let video: Bool
        let ago: TimeInterval
        let duration: TimeInterval
    }

    private static let calls: [Call] = [
        Call(peer: "1212", direction: .missed, video: false, ago: 2 * hour, duration: 0),
        Call(peer: "1213", direction: .outgoing, video: true, ago: 1 * day + 5 * hour, duration: 754),
        Call(peer: "1214", direction: .incoming, video: false, ago: 3 * day, duration: 95),
        Call(peer: "1212", direction: .incoming, video: true, ago: 5 * day, duration: 1210),
    ]

    /// Fills the store for `user` with the sample chats and calls, dated back from `now`. Returns false, and changes
    /// nothing, when the store already holds a chat or a call.
    @discardableResult
    public static func apply(to context: ModelContext, user: String, now: Date) throws -> Bool {
        guard try context.fetchCount(FetchDescriptor<Chat>()) == 0,
              try context.fetchCount(FetchDescriptor<CallRecord>()) == 0 else { return false }
        for contact in contacts {
            let seeded = lines(for: contact.name).map { line in
                ChatMessage(outgoing: line.outgoing, text: line.text, date: now.addingTimeInterval(-line.ago),
                            state: line.outgoing ? .delivered : .sent)
            }
            let last = seeded.map(\.date).max() ?? now
            // The newest chat of the day shows an unread badge.
            let chat = Chat(accountUser: user, peer: contact.peer, lastActivity: last,
                            unread: contact.peer == "1212" ? 2 : 0)
            chat.name = contact.name
            chat.messages = seeded
            context.insert(chat)
        }
        for call in calls {
            context.insert(CallRecord(accountUser: user, peer: call.peer, direction: call.direction, video: call.video,
                                      start: now.addingTimeInterval(-call.ago), duration: call.duration))
        }
        try context.save()
        return true
    }
}
