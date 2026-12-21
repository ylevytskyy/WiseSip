import Foundation
import SwiftData
import Testing
@testable import MessengerKit

@Suite @MainActor struct ChatStoreTests {
    private func makeContext() throws -> ModelContext {
        let container = try ModelContainer(
            for: AccountProfile.self, Chat.self, ChatMessage.self, CallRecord.self,
            configurations: ModelConfiguration(isStoredInMemoryOnly: true))
        return ModelContext(container)
    }

    private func message(_ text: String) -> ChatMessage {
        ChatMessage(coreID: nil, outgoing: true, text: text, date: Date(timeIntervalSince1970: 0), state: .sent)
    }

    private func seed(_ context: ModelContext) {
        let alice = Chat(accountUser: "1211", peer: "alice", lastActivity: Date(timeIntervalSince1970: 100))
        alice.messages = [message("hello there")]
        let bob = Chat(accountUser: "1211", peer: "Bobby", lastActivity: Date(timeIntervalSince1970: 300))
        bob.messages = [message("Lunch at NOON?")]
        let carol = Chat(accountUser: "1211", peer: "carol", lastActivity: Date(timeIntervalSince1970: 200))
        carol.messages = [message("hello again")]
        for chat in [alice, bob, carol] { context.insert(chat) }
    }

    @Test func emptySearchReturnsAllNewestActivityFirst() throws {
        let context = try makeContext()
        seed(context)
        let store = ChatStore(context: context)
        #expect(try store.chats(matching: "").map(\.peer) == ["Bobby", "carol", "alice"])
    }

    @Test func searchMatchesPeerCaseInsensitively() throws {
        let context = try makeContext()
        seed(context)
        let store = ChatStore(context: context)
        #expect(try store.chats(matching: "bOB").map(\.peer) == ["Bobby"])
    }

    @Test func searchMatchesMessageTextNewestFirst() throws {
        let context = try makeContext()
        seed(context)
        let store = ChatStore(context: context)
        #expect(try store.chats(matching: "HELLO").map(\.peer) == ["carol", "alice"])
        #expect(try store.chats(matching: "noon").map(\.peer) == ["Bobby"])
        #expect(try store.chats(matching: "nothing matches").isEmpty)
    }

    @Test func callsAreNewestFirst() throws {
        let context = try makeContext()
        for (index, direction) in [CallDirection.incoming, .outgoing, .missed].enumerated() {
            context.insert(CallRecord(accountUser: "1211", peer: "p\(index)", direction: direction, video: false,
                                      start: Date(timeIntervalSince1970: Double(index) * 10), duration: 5))
        }
        let calls = try ChatStore(context: context).calls()
        #expect(calls.map(\.peer) == ["p2", "p1", "p0"])
        #expect(calls.map(\.direction) == [.missed, .outgoing, .incoming])
    }

    @Test func enumsAreStoredAsRawStringsWithTypedAccessors() {
        let m = message("x")
        #expect(m.stateRaw == "sent")
        m.state = .delivered
        #expect(m.stateRaw == "delivered")
        m.stateRaw = "bogus"
        #expect(m.state == .failed)  // an unknown raw value reads as failed, never as delivered
    }
}
