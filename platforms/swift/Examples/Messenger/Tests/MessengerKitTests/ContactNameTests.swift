import Foundation
import SwiftData
import Testing
@testable import MessengerKit

/// The models as the app stored them before a chat had a name.
private enum StoreBeforeNames {
    @Model final class Chat {
        var accountUser: String
        var peer: String
        var lastActivity: Date
        var unread: Int
        @Relationship(deleteRule: .cascade) var messages: [ChatMessage] = []
        init(accountUser: String, peer: String) {
            self.accountUser = accountUser
            self.peer = peer
            lastActivity = Date(timeIntervalSince1970: 100)
            unread = 2
        }
    }

    @Model final class ChatMessage {
        var localID: UUID
        var coreID: UInt64?
        var outgoing: Bool
        var text: String
        var date: Date
        var stateRaw: String
        var failureReason: String?
        var encrypted: Bool
        var isSystem: Bool
        var repeatCount: Int = 1
        init(text: String) {
            localID = UUID()
            outgoing = false
            self.text = text
            date = Date(timeIntervalSince1970: 100)
            stateRaw = "sent"
            encrypted = true
            isSystem = false
        }
    }
}

@Suite @MainActor struct ContactNameTests {
    private func makeContext() throws -> ModelContext {
        let container = try ModelContainer(
            for: AccountProfile.self, Chat.self, ChatMessage.self, CallRecord.self,
            configurations: ModelConfiguration(isStoredInMemoryOnly: true))
        return ModelContext(container)
    }

    private func service(_ context: ModelContext) -> ChatService { ChatService(backend: FakeChatBackend(), context: context) }

    @Test func aContactIsShownByItsNameAndWithoutOneByItsNumber() throws {
        let context = try makeContext()
        let chat = Chat(accountUser: "1211", peer: "1213")
        context.insert(chat)
        #expect(chat.title == "1213")
        chat.name = "Sam"
        #expect(chat.title == "Sam")
        chat.name = "  "
        #expect(chat.title == "1213")
    }

    @Test func aNameIsKeptTrimmedForItsAccountOnlyAndABlankOneClearsIt() throws {
        let context = try makeContext()
        context.insert(Chat(accountUser: "1211", peer: "1213"))
        context.insert(Chat(accountUser: "1214", peer: "1213"))
        let service = service(context), store = ChatStore(context: context)
        service.setName(" Sam \n", user: "1211", peer: "1213")
        #expect(store.name(user: "1211", peer: "1213") == "Sam")
        #expect(store.name(user: "1214", peer: "1213") == nil)
        #expect(!context.hasChanges)
        service.setName("   ", user: "1211", peer: "1213")
        #expect(store.name(user: "1211", peer: "1213") == nil)
        #expect(try context.fetchCount(FetchDescriptor<Chat>()) == 2)
    }

    @Test func namingAPeerWithoutAChatMakesOneAndABlankNameMakesNone() throws {
        let context = try makeContext()
        let service = service(context), store = ChatStore(context: context)
        service.setName(" ", user: "1211", peer: "1213")
        #expect(try context.fetchCount(FetchDescriptor<Chat>()) == 0)
        service.setName("Sam", user: "1211", peer: "1213")
        #expect(store.name(user: "1211", peer: "1213") == "Sam")
        #expect(try context.fetchCount(FetchDescriptor<Chat>()) == 1)
    }

    @Test func theChatListShowsTheNameAndFindsItByNameAndByNumber() throws {
        let context = try makeContext()
        let sam = Chat(accountUser: "1211", peer: "1213", lastActivity: Date(timeIntervalSince1970: 200))
        sam.name = "Sam"
        context.insert(sam)
        context.insert(Chat(accountUser: "1211", peer: "1214", lastActivity: Date(timeIntervalSince1970: 100)))
        let list = ChatList(store: ChatStore(context: context))
        #expect(try list.rows(matching: "").map(\.title) == ["Sam", "1214"])
        #expect(try list.rows(matching: "sAM").map(\.peer) == ["1213"])
        #expect(try list.rows(matching: "1213").map(\.title) == ["Sam"])
    }

    @Test func theCallLogNamesAPeerByTheChatOfTheSameAccount() throws {
        let sam = Chat(accountUser: "1211", peer: "1213"), plain = Chat(accountUser: "1211", peer: "1214")
        sam.name = "Sam"
        func record(_ user: String, _ peer: String) -> CallRecord {
            CallRecord(accountUser: user, peer: peer, direction: .incoming, video: false, start: Date(), duration: 1)
        }
        let records = [record("1211", "1213"), record("1211", "1214"), record("1212", "1213"), record("1211", "1299")]
        #expect(records.map { $0.title(in: [sam, plain]) } == ["Sam", "1214", "1213", "1299"])
    }

    @Test func theSeededContactsHaveTheirNames() throws {
        let context = try makeContext()
        try DemoSeed.apply(to: context, user: "1211", now: Date())
        let store = ChatStore(context: context)
        #expect(["1212", "1213", "1214"].map { store.name(user: "1211", peer: $0) } == ["Alex", "Sam", "Robin"])
    }

    @Test func aStoreFromBeforeNamesOpensWithItsChats() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent("messenger-old-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let url = directory.appendingPathComponent("Messenger.store")
        do {
            let old = try ModelContainer(
                for: AccountProfile.self, StoreBeforeNames.Chat.self, StoreBeforeNames.ChatMessage.self, CallRecord.self,
                configurations: ModelConfiguration(url: url))
            let context = ModelContext(old)
            let chat = StoreBeforeNames.Chat(accountUser: "1211", peer: "1213")
            context.insert(chat)
            chat.messages = [StoreBeforeNames.ChatMessage(text: "hello")]
            try context.save()
        }
        let container = try ModelContainer(
            for: AccountProfile.self, Chat.self, ChatMessage.self, CallRecord.self, configurations: ModelConfiguration(url: url))
        let chat = try #require(try ModelContext(container).fetch(FetchDescriptor<Chat>()).first)
        #expect(chat.peer == "1213" && chat.unread == 2 && chat.name == nil)
        #expect(chat.messages.map(\.text) == ["hello"])
    }
}
