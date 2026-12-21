import Foundation
import SwiftData
import Testing
@testable import MessengerKit

@Suite @MainActor struct DemoSeedTests {
    /// The only names a seed may show: neutral first names, no brand, no real person.
    private static let neutralNames: Set<String> = ["Alex", "Sam", "Robin", "Taylor", "Jordan", "Casey"]
    private let now = Date(timeIntervalSince1970: 1_800_000_000)

    private func makeContext() throws -> ModelContext {
        let container = try ModelContainer(
            for: AccountProfile.self, Chat.self, ChatMessage.self, CallRecord.self,
            configurations: ModelConfiguration(isStoredInMemoryOnly: true))
        return ModelContext(container)
    }

    @Test func theSeedHasPeers1212To1214() {
        #expect(DemoSeed.contacts.map(\.peer) == ["1212", "1213", "1214"])
    }

    @Test func everyNameComesFromTheNeutralList() {
        #expect(!DemoSeed.contacts.isEmpty)
        for contact in DemoSeed.contacts {
            #expect(Self.neutralNames.contains(contact.name), "\(contact.name) is not on the neutral list")
        }
        #expect(Set(DemoSeed.contacts.map(\.name)).count == DemoSeed.contacts.count)
    }

    @Test func eachPeerGetsAChatOfTheUserWithMessagesThatNameThePeer() throws {
        let context = try makeContext()
        #expect(try DemoSeed.apply(to: context, user: "1211", now: now))
        let chats = try context.fetch(FetchDescriptor<Chat>())
        #expect(Set(chats.map(\.peer)) == ["1212", "1213", "1214"])
        for chat in chats {
            let name = try #require(DemoSeed.contacts.first { $0.peer == chat.peer }).name
            #expect(chat.accountUser == "1211")
            #expect(chat.messages.count >= 3)
            #expect(chat.messages.contains { $0.outgoing } && chat.messages.contains { !$0.outgoing })
            #expect(chat.messages.contains { $0.text.contains(name) }, "no text of \(chat.peer) names \(name)")
            #expect(chat.messages.allSatisfy { $0.date <= now && $0.state != .sending && !$0.isSystem })
            #expect(chat.lastActivity == chat.messages.map(\.date).max())
        }
    }

    @Test func theChatListShowsAnUnreadBadgeAndAnOlderDay() throws {
        let context = try makeContext()
        try DemoSeed.apply(to: context, user: "1211", now: now)
        let chats = try context.fetch(FetchDescriptor<Chat>())
        #expect(chats.contains { $0.unread > 0 })
        #expect(chats.contains { now.timeIntervalSince($0.lastActivity) > 24 * 3600 })
        #expect(chats.contains { now.timeIntervalSince($0.lastActivity) < 3 * 3600 })
    }

    @Test func theCallLogHasEveryDirectionAndBothKindsForTheseUsersOnly() throws {
        let context = try makeContext()
        try DemoSeed.apply(to: context, user: "1211", now: now)
        let calls = try context.fetch(FetchDescriptor<CallRecord>())
        #expect(Set(calls.map(\.direction)) == [.incoming, .outgoing, .missed])
        #expect(calls.contains { $0.video } && calls.contains { !$0.video })
        #expect(calls.allSatisfy { $0.accountUser == "1211" && ["1212", "1213", "1214"].contains($0.peer) && $0.start <= now })
        #expect(calls.filter { $0.direction == .missed }.allSatisfy { $0.duration == 0 })
    }

    @Test func aStoreThatHoldsChatsOrCallsIsLeftAlone() throws {
        let context = try makeContext()
        context.insert(Chat(accountUser: "1211", peer: "1299"))
        try context.save()
        #expect(try DemoSeed.apply(to: context, user: "1211", now: now) == false)
        #expect(try context.fetch(FetchDescriptor<Chat>()).map(\.peer) == ["1299"])
        #expect(try context.fetch(FetchDescriptor<CallRecord>()).isEmpty)

        let again = try makeContext()
        #expect(try DemoSeed.apply(to: again, user: "1211", now: now))
        #expect(try DemoSeed.apply(to: again, user: "1211", now: now) == false)
        #expect(try again.fetch(FetchDescriptor<Chat>()).count == 3)
    }
}
