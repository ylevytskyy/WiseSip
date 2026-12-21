import Foundation

/// What a later screen (the conversation, 4.9) opens: one account's chat with one peer. A chat that does not exist
/// yet is made by the first message.
public struct ChatTarget: Hashable, Sendable {
    public let user: String
    public let peer: String
    public init(user: String, peer: String) {
        self.user = user
        self.peer = peer
    }
}

/// Why the new-chat field was refused. `key` is the reason's key in the Chats table.
public enum NewChatRefusal: Error, Equatable, Sendable {
    case empty, hasSpaces

    public var key: String {
        switch self {
        case .empty: "newchat.error.empty"
        case .hasSpaces: "newchat.error.spaces"
        }
    }
}

public enum NewChatResolution: Equatable, Sendable {
    /// A chat with that peer exists under that account: open it.
    case existing(ChatTarget)
    case new(ChatTarget)

    public var target: ChatTarget {
        switch self {
        case let .existing(target), let .new(target): target
        }
    }
}

/// One row of the chat list.
public struct ChatRow: Identifiable {
    public let chat: Chat
    public let target: ChatTarget
    public let peer: String
    /// The peer's name, or the number when there is none.
    public let title: String
    /// The newest text of the chat (empty for a chat without messages).
    public let lastMessage: String
    public let time: String
    /// The unread count, or nil when there is none (no badge).
    public let badge: Int?

    public var id: ChatTarget { target }
}

/// The logic of the chat list and of the new-chat field. The clock, calendar and locale are injected.
@MainActor public struct ChatList {
    private let store: ChatStore
    private let now: () -> Date
    private let calendar: Calendar
    private let locale: Locale
    private let yesterday: String?

    /// `yesterday` is the word for the day before, from the Chats table (the system formatter spells it
    /// "Учора" in Ukrainian, where the app says "Вчора"); nil uses the formatter result.
    public init(store: ChatStore, now: @escaping () -> Date = { Date() }, calendar: Calendar = .current,
                locale: Locale = .current, yesterday: String? = nil) {
        self.yesterday = yesterday
        self.store = store
        self.now = now
        self.calendar = calendar
        self.locale = locale
    }

    /// The rows for `search`, in the order of `ChatStore.chats(matching:)` (an empty search is every chat).
    public func rows(matching search: String) throws -> [ChatRow] {
        let current = now()
        return try store.chats(matching: search).map { chat in
            let last = chat.messages.filter { !$0.isSystem }.max { $0.date < $1.date }
            return ChatRow(
                chat: chat, target: ChatTarget(user: chat.accountUser, peer: chat.peer), peer: chat.peer, title: chat.title,
                lastMessage: last?.text ?? "",
                time: Self.timeText(chat.lastActivity, now: current, calendar: calendar, locale: locale, yesterday: yesterday),
                badge: chat.unread > 0 ? chat.unread : nil)
        }
    }

    /// A time for today, "Yesterday" (localised) for the day before, a short date for anything older.
    public static func timeText(_ date: Date, now: Date, calendar: Calendar, locale: Locale,
                                yesterday: String? = nil) -> String {
        let formatter = DateFormatter()
        formatter.locale = locale
        formatter.calendar = calendar
        formatter.timeZone = calendar.timeZone
        if calendar.isDate(date, inSameDayAs: now) {
            formatter.dateStyle = .none
            formatter.timeStyle = .short
        } else {
            formatter.dateStyle = .short
            formatter.timeStyle = .none
            // Relative formatting only for yesterday: older days keep the plain date.
            let isYesterday = calendar.date(byAdding: .day, value: 1, to: date)
                .map { calendar.isDate($0, inSameDayAs: now) } ?? false
            if isYesterday, let yesterday { return yesterday }
            formatter.doesRelativeDateFormatting = isYesterday
        }
        return formatter.string(from: date)
    }

    /// Checks what was typed in the new-chat field for `user`'s account. Accepts a bare user, "sip:user" and
    /// "sip:user@host" (the host is dropped); the result is an existing chat with that peer or a new target.
    public func resolve(_ input: String, user: String) -> Result<NewChatResolution, NewChatRefusal> {
        var text = input.trimmingCharacters(in: .whitespacesAndNewlines)
        if text.lowercased().hasPrefix("sip:") { text = String(text.dropFirst(4)) }
        if let at = text.firstIndex(of: "@") { text = String(text[..<at]) }
        guard !text.isEmpty else { return .failure(.empty) }
        guard !text.contains(where: \.isWhitespace) else { return .failure(.hasSpaces) }
        let target = ChatTarget(user: user, peer: text)
        let exists = ((try? store.chats(matching: "")) ?? []).contains { $0.accountUser == user && $0.peer == text }
        return .success(exists ? .existing(target) : .new(target))
    }
}
