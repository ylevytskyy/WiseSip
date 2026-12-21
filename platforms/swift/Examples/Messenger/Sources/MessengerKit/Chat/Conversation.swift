import Foundation

/// The logic of the conversation screen: day groups, delivery marks, retry, the text the view localises,
/// the header note and the banner. The view only draws what these return.
public enum Conversation {
    public enum Side: Equatable, Sendable { case leading, trailing }
    public enum Mark: Equatable, Sendable { case clock, oneTick, twoTicks, warning }
    /// Text the view shows: `key` is a key of the Chats table, `raw` is shown as it is, `keyCount` is a table format
    /// string given the count.
    public enum Text: Equatable, Sendable { case key(String), raw(String), keyCount(String, Int) }
    public enum Note: Equatable, Sendable {
        case encrypted, notAllEncrypted
        /// The note's key in the Chats table.
        public var key: String {
            switch self {
            case .encrypted: "conv.note.encrypted"
            case .notAllEncrypted: "conv.note.mixed"
            }
        }
    }
    public enum Banner: Equatable, Sendable { case none, keyChanged(safetyNumber: String) }

    public struct Item {
        public let message: ChatMessage
        public let side: Side
    }

    public struct DayGroup {
        /// The start of the day.
        public let day: Date
        public let items: [Item]
    }

    /// The chat of `target`, or nil before its first send (a chat is made by the first message).
    @MainActor public static func chat(for target: ChatTarget, in store: ChatStore) throws -> Chat? {
        try store.chats(matching: "").first { $0.accountUser == target.user && $0.peer == target.peer }
    }

    /// Messages grouped by calendar day, oldest day first, each day oldest message first. Outgoing sit on the
    /// trailing side, incoming (and system rows) on the leading side.
    @MainActor public static func groups(of messages: [ChatMessage], calendar: Calendar) -> [DayGroup] {
        let sorted = messages.enumerated().sorted { ($0.element.date, $0.offset) < ($1.element.date, $1.offset) }.map(\.element)
        var result: [DayGroup] = []
        var current: (day: Date, items: [Item])?
        for message in sorted {
            let day = calendar.startOfDay(for: message.date)
            if current?.day != day {
                if let current { result.append(DayGroup(day: current.day, items: current.items)) }
                current = (day, [])
            }
            current?.items.append(Item(message: message, side: message.outgoing && !message.isSystem ? .trailing : .leading))
        }
        if let current { result.append(DayGroup(day: current.day, items: current.items)) }
        return result
    }

    /// The mark of an outgoing message; nil for incoming and system rows.
    @MainActor public static func mark(for message: ChatMessage) -> Mark? {
        guard message.outgoing, !message.isSystem else { return nil }
        switch message.state {
        case .sending: return .clock
        case .sent: return .oneTick
        case .delivered: return .twoTicks
        case .failed: return .warning
        }
    }

    /// Only a failed outgoing message offers "Retry" (the same rule as `ChatService.retry`).
    @MainActor public static func offersRetry(_ message: ChatMessage) -> Bool {
        message.outgoing && !message.isSystem && message.state == .failed
    }

    /// The text of a row: a system row's stored key becomes a table key, anything else is shown as stored.
    @MainActor public static func text(of message: ChatMessage) -> Text {
        guard message.isSystem, message.text == ChatService.undecryptableText else { return .raw(message.text) }
        return message.repeatCount > 1 ? .keyCount("chat.undecryptable.many", message.repeatCount) : .key(ChatService.undecryptableText)
    }

    /// Known Core and SDK failure reasons (and the SDK's enum names) and the `failure.*` key that says each in words.
    private static let failureKeys: [String: String] = [
        "queue full": "queueFull", "no key bundle": "noKeyBundle", "no session with the new key": "noSession",
        "the phone stopped": "phoneStopped", "stopped": "phoneStopped",
        "the phone is not registered": "notRegistered", "notRegistered": "notRegistered",
        "the message was refused": "refused", "timeout": "timeout", "invalidArgument": "invalidArgument",
    ]

    /// Why a failed message failed: a `SendRefusal` raw value is a table key, any other reason is shown as stored.
    @MainActor public static func failure(of message: ChatMessage) -> Text? {
        guard message.outgoing, message.state == .failed, let reason = message.failureReason else { return nil }
        if SendRefusal(rawValue: reason) != nil { return .key("failure.\(reason)") }
        return failureKeys[reason].map { .key("failure.\($0)") } ?? .raw(reason)
    }

    /// "End-to-end encrypted" unless an incoming (non-system) message came unencrypted.
    @MainActor public static func note(for messages: [ChatMessage]) -> Note {
        messages.contains { !$0.outgoing && !$0.isSystem && !$0.encrypted } ? .notAllEncrypted : .encrypted
    }

    /// An incoming bubble that came without end-to-end encryption carries a "Not encrypted" mark.
    @MainActor public static func showsUnencryptedMark(_ message: ChatMessage) -> Bool {
        !message.outgoing && !message.isSystem && !message.encrypted
    }

    /// The note under the key-change banner for a refused decision; nil when none was refused.
    public static func keyChangeNote(for reason: String?) -> Text? {
        guard let reason else { return nil }
        return reason == "invalidArgument" ? .key("conv.keychange.refused") : .raw(reason)
    }

    public static func banner(for trust: PeerTrust) -> Banner {
        switch trust {
        case let .keyChanged(number): .keyChanged(safetyNumber: number)
        case .unknown, .trusted: .none
        }
    }

    /// The banners the screen draws for the peer, top to bottom (the view draws exactly these; the automation counts them).
    public static func banners(for trust: PeerTrust) -> [Banner] {
        let banner = banner(for: trust)
        return banner == .none ? [] : [banner]
    }

}

/// What Return does in the composer.
public enum SendKeyPolicy {
    public enum Platform: Sendable {
        case macOS, iOS
        public static var current: Platform {
            #if os(macOS)
            .macOS
            #else
            .iOS
            #endif
        }
    }
    public struct Modifiers: Sendable {
        public var shift: Bool
        public init(shift: Bool) { self.shift = shift }
    }
    public enum Action: Equatable, Sendable { case send, newline }

    /// macOS: Return sends, Shift-Return adds a line. iOS: Return adds a line; the button sends.
    public static func action(forReturn modifiers: Modifiers, on platform: Platform) -> Action {
        platform == .macOS && !modifiers.shift ? .send : .newline
    }
}

/// The text the Core takes on a UDP account whatever the short names (a copy of `E2E_TEXT_MAX_UDP`; longer names lower
/// the Core's limit, and its refusal is shown as "too long" too).
public let udpTextLimitBytes = 192

/// The composer's text rules: bytes, not characters (the account's limit, `ChatService.textLimit(user:)`).
public struct ComposerState: Sendable {
    /// The counter shows past this many bytes (earlier for a limit below 548).
    public static let counterFromBytes = 500
    /// The counter shows at the latest this many bytes before the limit.
    public static let counterMargin = 48
    public let text: String
    public let limit: Int
    public init(text: String, limit: Int = textLimitBytes) {
        self.text = text
        self.limit = limit
    }

    public var bytes: Int { text.utf8.count }
    /// Not all-blank and within the limit.
    public var canSend: Bool {
        !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && bytes <= limit
    }
    public var isTooLong: Bool { bytes > limit }
    /// Bytes left, negative past the limit. Shown from 500 bytes, or from 48 bytes before a lower limit (UDP), so the
    /// counter never starts past the limit.
    public var bytesLeft: Int? { bytes > min(Self.counterFromBytes, limit - Self.counterMargin) ? limit - bytes : nil }
}
