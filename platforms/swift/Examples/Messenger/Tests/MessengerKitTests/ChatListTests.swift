import Foundation
import SwiftData
import Testing
@testable import MessengerKit

@Suite @MainActor struct ChatListTests {
    private let utc = TimeZone(identifier: "UTC")!
    private var calendar: Calendar {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = utc
        return calendar
    }

    private func date(_ year: Int, _ month: Int, _ day: Int, _ hour: Int = 12, _ minute: Int = 0) -> Date {
        calendar.date(from: DateComponents(year: year, month: month, day: day, hour: hour, minute: minute))!
    }

    /// 10 Dec 2026, 15:00 UTC.
    private var now: Date { date(2026, 12, 10, 15, 0) }

    private func makeContext() throws -> ModelContext {
        let container = try ModelContainer(
            for: AccountProfile.self, Chat.self, ChatMessage.self, CallRecord.self,
            configurations: ModelConfiguration(isStoredInMemoryOnly: true))
        return ModelContext(container)
    }

    private func message(_ text: String, _ at: Date, outgoing: Bool = false, system: Bool = false) -> ChatMessage {
        ChatMessage(outgoing: outgoing, text: text, date: at, state: .sent, isSystem: system)
    }

    private func chat(_ peer: String, user: String = "1211", at: Date, unread: Int = 0, _ messages: [ChatMessage]) -> Chat {
        let chat = Chat(accountUser: user, peer: peer, lastActivity: at, unread: unread)
        chat.messages = messages
        return chat
    }

    /// The app's own word for "Yesterday", read from the shipped Chats table, so the test fails if the table lacks it.
    private func yesterdayWord(_ language: String) throws -> String? {
        try StringsParity.load(table: "Chats", language: language, in: StringsParity.resources)?["list.yesterday"]
    }

    private func list(_ context: ModelContext, locale: String = "en_US") throws -> ChatList {
        ChatList(store: ChatStore(context: context), now: { now }, calendar: calendar, locale: Locale(identifier: locale),
                 yesterday: try yesterdayWord(String(locale.prefix(2))))
    }

    // MARK: 1. rows: time, last message, badge

    @Test func rowsShowATimeYesterdayAndADateTheNewestTextAndTheBadge() throws {
        let context = try makeContext()
        let today = chat("today", at: date(2026, 12, 10, 9, 5), unread: 3, [
            message("older", date(2026, 12, 10, 8, 0)), message("newest text", date(2026, 12, 10, 9, 5)),
            message("system row", date(2026, 12, 10, 9, 6), system: true),
        ])
        let yesterday = chat("yesterday", at: date(2026, 12, 9, 23, 30), [message("y", date(2026, 12, 9, 23, 30))])
        let old = chat("old", at: date(2025, 3, 4, 10, 0), [message("o", date(2025, 3, 4, 10, 0))])
        for chat in [today, yesterday, old] { context.insert(chat) }

        let rows = try list(context).rows(matching: "")
        #expect(rows.map(\.peer) == ["today", "yesterday", "old"])
        #expect(rows[0].time == "9:05\u{202F}AM")
        #expect(rows[1].time == "Yesterday")
        #expect(rows[2].time == "3/4/25")
        #expect(rows[0].lastMessage == "newest text")
        #expect(rows[0].badge == 3)
        #expect(rows[1].badge == nil)
        #expect(rows[0].target == ChatTarget(user: "1211", peer: "today"))
    }

    @Test func yesterdayReadsVchoraInUkrainian() throws {
        let context = try makeContext()
        context.insert(chat("y", at: date(2026, 12, 9, 23, 30), [message("y", date(2026, 12, 9, 23, 30))]))
        context.insert(chat("t", at: date(2026, 12, 10, 9, 5), [message("t", date(2026, 12, 10, 9, 5))]))
        let rows = try list(context, locale: "uk_UA").rows(matching: "")
        #expect(rows.map(\.time) == ["09:05", "Вчора"])
    }

    @Test func aChatWithoutMessagesHasAnEmptyLastMessage() throws {
        let context = try makeContext()
        context.insert(chat("empty", at: date(2026, 12, 10, 9, 5), []))
        #expect(try list(context).rows(matching: "").first?.lastMessage == "")
    }

    // MARK: 2. search

    @Test func searchRowsAreTheStoreResultsInOrderAndClearingRestoresAll() throws {
        let context = try makeContext()
        context.insert(chat("alice", at: date(2026, 12, 1), [message("lunch", date(2026, 12, 1))]))
        context.insert(chat("bob", at: date(2026, 12, 3), [message("hello", date(2026, 12, 3))]))
        context.insert(chat("carol", at: date(2026, 12, 2), [message("hello again", date(2026, 12, 2))]))
        let list = try list(context)
        #expect(try list.rows(matching: "HELLO").map(\.peer) == ["bob", "carol"])
        #expect(try list.rows(matching: "").map(\.peer) == ["bob", "carol", "alice"])
    }

    // MARK: 3. new chat target

    @Test(arguments: ["1212", "sip:1212@127.0.0.1", " 1212 ", "SIP:1212", "1212@127.0.0.1"])
    func aTargetIsAcceptedAndNormalised(input: String) throws {
        let context = try makeContext()
        let result = try list(context).resolve(input, user: "1211")
        #expect(result == .success(.new(ChatTarget(user: "1211", peer: "1212"))))
    }

    @Test(arguments: [("", NewChatRefusal.empty), ("   ", .empty), ("12 12", .hasSpaces), ("sip:", .empty), ("sip:@host", .empty)])
    func aBadTargetIsRefusedWithAReason(input: String, reason: NewChatRefusal) throws {
        let context = try makeContext()
        #expect(try list(context).resolve(input, user: "1211") == .failure(reason))
    }

    @Test func anExistingChatOpensInsteadOfANewOne() throws {
        let context = try makeContext()
        context.insert(chat("1212", at: date(2026, 12, 1), [message("hi", date(2026, 12, 1))]))
        context.insert(chat("1213", user: "1214", at: date(2026, 12, 1), []))
        let list = try list(context)
        #expect(list.resolve("sip:1212@127.0.0.1", user: "1211") == .success(.existing(ChatTarget(user: "1211", peer: "1212"))))
        // The same peer under another account is a different chat.
        #expect(list.resolve("1213", user: "1211") == .success(.new(ChatTarget(user: "1211", peer: "1213"))))
    }

    @Test func everyRefusalHasAKeyInTheChatsTable() {
        for reason in [NewChatRefusal.empty, .hasSpaces] { #expect(reason.key.hasPrefix("newchat.error.")) }
    }
}
