import Foundation
import SwiftData
import Testing
import WiseSip
@testable import MessengerKit

@Suite @MainActor struct ChatServiceTests {
    @Test func aViewReadingTheTrustOfAPeerIsToldWhenAKeyChanges() throws {
        let (_, _, service) = try rig()
        nonisolated(unsafe) var told = false
        withObservationTracking { _ = service.trust(user: "1211", peer: "1212") } onChange: { told = true }
        service.handle(.keyChanged(user: "1211", peer: "1212", safetyNumber: "n1"))
        #expect(told)
    }

    private func rig() throws -> (FakeChatBackend, ModelContext, ChatService) {
        let container = try ModelContainer(
            for: AccountProfile.self, Chat.self, ChatMessage.self, CallRecord.self,
            configurations: ModelConfiguration(isStoredInMemoryOnly: true))
        let context = ModelContext(container)
        let backend = FakeChatBackend()
        return (backend, context, ChatService(backend: backend, context: context))
    }

    private func chat(_ context: ModelContext, user: String = "1211", peer: String = "1212") throws -> Chat? {
        try context.fetch(FetchDescriptor<Chat>()).first { $0.accountUser == user && $0.peer == peer }
    }

    private func only(_ context: ModelContext, user: String = "1211", peer: String = "1212") throws -> ChatMessage {
        let messages = try #require(try chat(context, user: user, peer: peer)).messages
        return try #require(messages.first)
    }

    // 1
    @Test func aSendGoesSendingThenSentWithTheReceiptIdAndDeliveredMakesItDelivered() async throws {
        let (backend, context, service) = try rig()
        backend.outcomes = [.success(7)]
        var seenDuringSend: DeliveryState?
        backend.duringSend = { seenDuringSend = try? self.only(context).state }
        await service.send("hi", to: "1212", from: "1211")
        let message = try only(context)
        #expect(seenDuringSend == .sending)
        #expect(message.state == .sent)
        #expect(message.coreID == 7)
        #expect(message.outgoing)
        service.handle(.delivered(user: "1211", id: 7))
        #expect(message.state == .delivered)
    }

    @Test func aDeliveredThatOvertakesTheReceiptStillEndsDelivered() async throws {
        let (backend, context, service) = try rig()
        backend.outcomes = [.success(7)]
        backend.duringSend = { service.handle(.delivered(user: "1211", id: 7)) }
        await service.send("hi", to: "1212", from: "1211")
        #expect(try only(context).state == .delivered)
    }

    @Test func aDeliveredOfAnotherAccountChangesNothing() async throws {
        let (backend, context, service) = try rig()
        backend.outcomes = [.success(7)]
        backend.duringSend = { service.handle(.delivered(user: "1299", id: 7)) }
        await service.send("hi", to: "1212", from: "1211")
        service.handle(.delivered(user: "1299", id: 7))
        #expect(try only(context).state == .sent)
        service.handle(.delivered(user: "1211", id: 7))
        #expect(try only(context).state == .delivered)
    }

    @Test func aDeliveredEarlyForANewMessageIsKeptEvenWhenAnOlderMessageHasTheSameId() async throws {
        let (backend, context, service) = try rig()
        let chat = Chat(accountUser: "1211", peer: "1212")
        context.insert(chat)
        chat.messages.append(ChatMessage(coreID: 7, outgoing: true, text: "old", state: .delivered))
        backend.outcomes = [.success(7)]
        backend.duringSend = { service.handle(.delivered(user: "1211", id: 7)) }
        await service.send("new", to: "1212", from: "1211")
        let new = try #require(chat.messages.first { $0.text == "new" })
        #expect(new.state == .delivered)
    }

    @Test func retryDoesNothingUnlessTheMessageFailed() async throws {
        let (backend, context, service) = try rig()
        backend.outcomes = [.success(7)]
        await service.send("hi", to: "1212", from: "1211")
        let message = try only(context)
        await service.retry(message)
        #expect(message.state == .sent)
        #expect(message.coreID == 7)
        #expect(backend.sent.count == 1)
    }

    // 2
    @Test func aFailedSendStoresTheReasonAndRetryReusesTheSameMessageWithANewId() async throws {
        let (backend, context, service) = try rig()
        backend.outcomes = [.failure(.failed(status: 404, reason: "Not Found")), .success(9)]
        await service.send("hi", to: "1212", from: "1211")
        let message = try only(context)
        #expect(message.state == .failed)
        #expect(message.failureReason == "Not Found")
        let localID = message.localID
        await service.retry(message)
        #expect(try #require(try chat(context)).messages.count == 1)
        #expect(message.localID == localID)
        #expect(message.state == .sent)
        #expect(message.coreID == 9)
        #expect(message.failureReason == nil)
        #expect(backend.sent.map(\.text) == ["hi", "hi"])
    }

    @Test func aTextOverTheLimitIsRefusedTooLongWithoutCallingTheBackend() async throws {
        let (backend, context, service) = try rig()
        await service.send(String(repeating: "я", count: 275), to: "1212", from: "1211")  // 550 bytes
        let message = try only(context)
        #expect(message.state == .failed)
        #expect(message.failureReason == SendRefusal.tooLong.rawValue)
        #expect(backend.sent.isEmpty)
        await service.send(String(repeating: "a", count: textLimitBytes), to: "1212", from: "1211")
        #expect(backend.sent.count == 1)
    }

    private func addAccount(_ context: ModelContext, user: String = "1211", transport: String) throws {
        context.insert(AccountProfile(user: user, domain: "pbx.example", port: 5060, transportRaw: transport))
        try context.save()
    }

    @Test func aTextOf300BytesOnAUDPAccountIsRefusedTooLongNotCouldNotBeSent() async throws {
        let (backend, context, service) = try rig()
        try addAccount(context, transport: "udp")
        await service.send(String(repeating: "a", count: 300), to: "1212", from: "1211")
        let message = try only(context)
        #expect(message.state == .failed)
        #expect(message.failureReason == SendRefusal.tooLong.rawValue)
        #expect(backend.sent.isEmpty)
    }

    @Test func theCoreRefusingAShortTextOnAUDPAccountIsShownTooLongAndOnTLSItStaysInvalidArgument() async throws {
        let (backend, context, service) = try rig()
        try addAccount(context, user: "1211", transport: "udp")
        try addAccount(context, user: "1213", transport: "tls")
        backend.outcomes = [.failure(.invalidArgument), .failure(.invalidArgument)]
        // 100 bytes is within the floor of UDP, but long names make the Core refuse it.
        await service.send(String(repeating: "a", count: 100), to: "1212", from: "1211")
        await service.send(String(repeating: "a", count: 100), to: "1212", from: "1213")
        #expect(try only(context, user: "1211").failureReason == SendRefusal.tooLong.rawValue)
        #expect(try only(context, user: "1213").failureReason == "invalidArgument")
    }

    @Test func theTextLimitFollowsTheTransportOfTheAccountAndTheComposerTakesIt() throws {
        let (_, context, service) = try rig()
        try addAccount(context, user: "1211", transport: "udp")
        try addAccount(context, user: "1213", transport: "tcp")
        #expect(service.textLimit(user: "1211") == udpTextLimitBytes)
        #expect(service.textLimit(user: "1213") == textLimitBytes)
        #expect(service.textLimit(user: "9999") == textLimitBytes)
        let text = String(repeating: "a", count: udpTextLimitBytes + 1)
        #expect(!ComposerState(text: text, limit: udpTextLimitBytes).canSend)
        #expect(ComposerState(text: text).canSend)
    }

    // 3
    @Test func aReceivedTextCreatesTheChatCountsUnreadAndMarkReadClearsIt() async throws {
        let (_, context, service) = try rig()
        service.handle(.received(user: "1211", from: "1212", text: "hello", encrypted: true))
        let chat = try #require(try chat(context))
        #expect(chat.unread == 1)
        let message = try #require(chat.messages.first)
        #expect(message.text == "hello")
        #expect(message.encrypted)
        #expect(!message.outgoing)
        service.markRead(chat)
        #expect(chat.unread == 0)
        service.handle(.received(user: "1211", from: "1212", text: "again", encrypted: false))
        #expect(chat.unread == 1)
        #expect(chat.messages.count == 2)
        #expect(chat.messages.first { $0.text == "again" }?.encrypted == false)
    }

    // 4
    @Test func aKeyChangeBlocksSendsUntilTheUserDecides() async throws {
        let (backend, context, service) = try rig()
        service.handle(.keyChanged(user: "1211", peer: "1212", safetyNumber: "n1"))
        #expect(service.trust(user: "1211", peer: "1212") == .keyChanged(safetyNumber: "n1"))
        await service.send("hi", to: "1212", from: "1211")
        #expect(try only(context).failureReason == SendRefusal.keyChangePending.rawValue)
        #expect(backend.sent.isEmpty)
        service.handle(.keyChanged(user: "1211", peer: "1212", safetyNumber: "n1"))  // a restart
        try await service.acceptKeyChange(user: "1211", peer: "1212")
        #expect(backend.accepted == ["n1"])
        #expect(service.trust(user: "1211", peer: "1212") == .trusted(safetyNumber: "n1"))
        await service.send("again", to: "1212", from: "1211")
        #expect(backend.sent.map(\.text) == ["again"])
    }

    @Test func rejectingAKeyChangeKeepsThePeerOnTheIdentityTrustedBefore() async throws {
        let (backend, _, service) = try rig()
        service.handle(.trusted(user: "1211", peer: "1212", safetyNumber: "n0"))
        service.handle(.keyChanged(user: "1211", peer: "1212", safetyNumber: "n1"))
        try await service.rejectKeyChange(user: "1211", peer: "1212")
        #expect(backend.rejected == ["n1"])
        #expect(service.trust(user: "1211", peer: "1212") == .trusted(safetyNumber: "n0"))
        await service.send("hi", to: "1212", from: "1211")
        #expect(backend.sent.map(\.text) == ["hi"])
        // A later key change is a new decision.
        service.handle(.keyChanged(user: "1211", peer: "1212", safetyNumber: "n2"))
        #expect(service.trust(user: "1211", peer: "1212") == .keyChanged(safetyNumber: "n2"))
    }

    @Test func rejectingAKeyChangeOfAPeerNeverTrustedHereLeavesItUnknownAndSendable() async throws {
        let (backend, _, service) = try rig()
        service.handle(.keyChanged(user: "1211", peer: "1212", safetyNumber: "n1"))
        try await service.rejectKeyChange(user: "1211", peer: "1212")
        #expect(service.trust(user: "1211", peer: "1212") == .unknown)
        await service.send("hi", to: "1212", from: "1211")
        #expect(backend.sent.map(\.text) == ["hi"])
    }

    @Test func aStrayTrustedEventDoesNotClearAPendingKeyChange() async throws {
        let (backend, context, service) = try rig()
        service.handle(.keyChanged(user: "1211", peer: "1212", safetyNumber: "n1"))
        service.handle(.trusted(user: "1211", peer: "1212", safetyNumber: "n0"))
        #expect(service.trust(user: "1211", peer: "1212") == .keyChanged(safetyNumber: "n1"))
        await service.send("hi", to: "1212", from: "1211")
        #expect(try only(context).failureReason == SendRefusal.keyChangePending.rawValue)
        #expect(backend.sent.isEmpty)
    }

    @Test func decidingTheNewerOfTwoKeyChangesLeavesTheOlderBannerAndTheSendBlock() async throws {
        let (backend, context, service) = try rig()
        service.handle(.keyChanged(user: "1211", peer: "1212", safetyNumber: "b"))
        service.handle(.keyChanged(user: "1211", peer: "1212", safetyNumber: "c"))
        try await service.acceptKeyChange(user: "1211", peer: "1212")  // the newer one
        #expect(backend.accepted == ["c"])
        #expect(service.trust(user: "1211", peer: "1212") == .keyChanged(safetyNumber: "b"))
        await service.send("hi", to: "1212", from: "1211")
        #expect(try only(context).failureReason == SendRefusal.keyChangePending.rawValue)
        #expect(backend.sent.isEmpty)
        try await service.acceptKeyChange(user: "1211", peer: "1212")
        #expect(backend.accepted == ["c", "b"])
        #expect(service.trust(user: "1211", peer: "1212") == .trusted(safetyNumber: "b"))
    }

    @Test func anAcceptThatThrowsInvalidArgumentGoesBackToTheTrustHeldBeforeAndSaysWhy() async throws {
        let (backend, _, service) = try rig()
        service.handle(.trusted(user: "1211", peer: "1212", safetyNumber: "n0"))
        service.handle(.keyChanged(user: "1211", peer: "1212", safetyNumber: "n1"))
        #expect(service.keyChangeFailure(user: "1211", peer: "1212") == nil)
        backend.decisionError = PhoneError.invalidArgument
        try await service.acceptKeyChange(user: "1211", peer: "1212")
        #expect(service.trust(user: "1211", peer: "1212") == .trusted(safetyNumber: "n0"))
        #expect(service.keyChangeFailure(user: "1211", peer: "1212") == "invalidArgument")
        backend.decisionError = nil
        await service.send("hi", to: "1212", from: "1211")
        #expect(backend.sent.map(\.text) == ["hi"])
    }

    @Test func aRefusedDecisionDropsOnlyThatChangeAndTheOtherStaysPendingAndBlocksSends() async throws {
        let (backend, context, service) = try rig()
        service.handle(.trusted(user: "1211", peer: "1212", safetyNumber: "n0"))
        service.handle(.keyChanged(user: "1211", peer: "1212", safetyNumber: "b"))
        service.handle(.keyChanged(user: "1211", peer: "1212", safetyNumber: "c"))
        backend.decisionError = PhoneError.invalidArgument
        try await service.acceptKeyChange(user: "1211", peer: "1212")  // c is refused
        #expect(service.pendingKeyChanges(user: "1211", peer: "1212") == ["b"])
        #expect(service.trust(user: "1211", peer: "1212") == .keyChanged(safetyNumber: "b"))
        #expect(service.keyChangeFailure(user: "1211", peer: "1212") == "invalidArgument")
        await service.send("hi", to: "1212", from: "1211")
        #expect(try only(context).failureReason == SendRefusal.keyChangePending.rawValue)
        #expect(backend.sent.isEmpty)
    }

    @Test func twoReceivedTextsInAClosedChatCountTwoUnread() async throws {
        let (_, context, service) = try rig()
        service.handle(.received(user: "1211", from: "1212", text: "one", encrypted: true))
        service.handle(.received(user: "1211", from: "1212", text: "two", encrypted: true))
        #expect(try #require(try chat(context)).unread == 2)
    }

    @Test func aReceivedTextMovesTheChatToTheTopOfTheList() async throws {
        let (_, context, service) = try rig()
        let now = Date()
        let older = Chat(accountUser: "1211", peer: "1212", lastActivity: now.addingTimeInterval(-1000))
        let newer = Chat(accountUser: "1211", peer: "1213", lastActivity: now.addingTimeInterval(-500))
        context.insert(older)
        context.insert(newer)
        let store = ChatStore(context: context)
        #expect(try store.chats(matching: "").map(\.peer) == ["1213", "1212"])
        service.handle(.received(user: "1211", from: "1212", text: "hi", encrypted: true))
        #expect(older.lastActivity > now.addingTimeInterval(-5))
        #expect(try store.chats(matching: "").map(\.peer) == ["1212", "1213"])
    }

    @Test func aWrongStateWithoutAPendingKeyChangeMeansEndToEndIsOff() async throws {
        let (backend, context, service) = try rig()
        backend.outcomes = [.failure(.wrongState)]
        await service.send("hi", to: "1212", from: "1211")
        let message = try only(context)
        #expect(message.state == .failed)
        #expect(message.failureReason == SendRefusal.endToEndOff.rawValue)
    }

    @Test func undecryptableEventsOfAKnownPeerCollapseIntoOneRowWithACountAndTheLastTime() async throws {
        let (_, context, service) = try rig()
        service.handle(.received(user: "1211", from: "1212", text: "hi", encrypted: true))
        service.handle(.undecryptable(user: "1211", peer: "1212"))
        let chat = try #require(try chat(context))
        let rows = { chat.messages.filter(\.isSystem) }
        let row = try #require(rows().first)
        #expect(!row.outgoing)
        #expect(row.repeatCount == 1)
        let first = row.date
        try await Task.sleep(for: .milliseconds(20))
        service.handle(.undecryptable(user: "1211", peer: "1212"))
        service.handle(.undecryptable(user: "1211", peer: "1212"))
        #expect(rows().count == 1)
        #expect(try #require(rows().first).repeatCount == 3)
        #expect(try #require(rows().first).date > first)
        #expect(chat.messages.count == 2)
    }

    @Test func aThousandUndecryptableEventsFromAThousandNewSendersMakeNoChatAndNoRow() async throws {
        let (_, context, service) = try rig()
        for n in 0..<1000 { service.handle(.undecryptable(user: "1211", peer: "9\(n)")) }
        #expect(try context.fetch(FetchDescriptor<Chat>()).isEmpty)
        #expect(try context.fetch(FetchDescriptor<ChatMessage>()).isEmpty)
    }
}
