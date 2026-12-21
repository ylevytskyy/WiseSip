import Foundation
import SwiftData
import Testing
@testable import MessengerKit

@Suite @MainActor struct ConversationTests {
    private var calendar: Calendar {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "UTC")!
        return calendar
    }

    private func date(_ day: Int, _ hour: Int = 12) -> Date {
        calendar.date(from: DateComponents(year: 2026, month: 12, day: day, hour: hour))!
    }

    private func msg(_ text: String, _ at: Date, outgoing: Bool = false, state: DeliveryState = .sent,
                     encrypted: Bool = true, system: Bool = false, reason: String? = nil) -> ChatMessage {
        ChatMessage(outgoing: outgoing, text: text, date: at, state: state, failureReason: reason,
                    encrypted: encrypted, isSystem: system)
    }

    private func store() throws -> (ModelContext, ChatStore) {
        let container = try ModelContainer(
            for: AccountProfile.self, Chat.self, ChatMessage.self, CallRecord.self,
            configurations: ModelConfiguration(isStoredInMemoryOnly: true))
        let context = ModelContext(container)
        return (context, ChatStore(context: context))
    }

    // MARK: 1. day groups and sides

    @Test func messagesAcrossThreeDaysGroupInOrderWithSides() {
        let list = [msg("c", date(10, 9), outgoing: true), msg("a", date(8, 20)), msg("b", date(9, 8), outgoing: true),
                    msg("a2", date(8, 21), outgoing: true)]
        let groups = Conversation.groups(of: list, calendar: calendar)
        #expect(groups.map(\.day) == [date(8, 0), date(9, 0), date(10, 0)].map { calendar.startOfDay(for: $0) })
        #expect(groups.map { $0.items.map(\.message.text) } == [["a", "a2"], ["b"], ["c"]])
        guard groups.count == 3 else { return }
        #expect(groups[0].items.map(\.side) == [.leading, .trailing])
        #expect(groups[1].items[0].side == .trailing)
    }

    @Test func aChatThatDoesNotExistYetFindsNoMessagesByAccountAndPeer() throws {
        let (context, store) = try store()
        let target = ChatTarget(user: "1211", peer: "1212")
        #expect(try Conversation.chat(for: target, in: store) == nil)
        #expect(Conversation.groups(of: try Conversation.chat(for: target, in: store)?.messages ?? [], calendar: calendar).isEmpty)
        let chat = Chat(accountUser: "1211", peer: "1212")
        context.insert(chat)
        #expect(try Conversation.chat(for: target, in: store) === chat)
        #expect(try Conversation.chat(for: ChatTarget(user: "1213", peer: "1212"), in: store) == nil)
    }

    // MARK: 2. marks and retry

    @Test func eachDeliveryStateHasItsMarkAndOnlyAFailedOutgoingOffersRetry() {
        #expect(Conversation.mark(for: msg("x", date(1), outgoing: true, state: .sending)) == .clock)
        #expect(Conversation.mark(for: msg("x", date(1), outgoing: true, state: .sent)) == .oneTick)
        #expect(Conversation.mark(for: msg("x", date(1), outgoing: true, state: .delivered)) == .twoTicks)
        #expect(Conversation.mark(for: msg("x", date(1), outgoing: true, state: .failed)) == .warning)
        #expect(Conversation.mark(for: msg("x", date(1))) == nil)  // incoming: no mark
        for state in [DeliveryState.sending, .sent, .delivered] {
            #expect(!Conversation.offersRetry(msg("x", date(1), outgoing: true, state: state)))
        }
        #expect(Conversation.offersRetry(msg("x", date(1), outgoing: true, state: .failed)))
        #expect(!Conversation.offersRetry(msg("x", date(1), outgoing: false, state: .failed)))
        #expect(!Conversation.offersRetry(msg("x", date(1), outgoing: true, state: .failed, system: true)))
    }

    @Test func storedKeysAreMappedToTheTableWithAFallbackToTheRawText() {
        #expect(Conversation.text(of: msg(ChatService.undecryptableText, date(1), system: true)) == .key("chat.undecryptable"))
        #expect(Conversation.text(of: msg("hello", date(1))) == .raw("hello"))
        #expect(Conversation.text(of: msg(ChatService.undecryptableText, date(1))) == .raw("chat.undecryptable"))
        for refusal in [SendRefusal.keyChangePending, .endToEndOff, .tooLong] {
            let failed = msg("x", date(1), outgoing: true, state: .failed, reason: refusal.rawValue)
            #expect(Conversation.failure(of: failed) == .key("failure.\(refusal.rawValue)"))
        }
        #expect(Conversation.failure(of: msg("x", date(1), outgoing: true, state: .failed, reason: "Busy Here")) == .raw("Busy Here"))
        #expect(Conversation.failure(of: msg("x", date(1), outgoing: true, state: .failed)) == nil)
        #expect(Conversation.failure(of: msg("x", date(1), outgoing: true, state: .sent, reason: "old")) == nil)
    }

    // MARK: 3. composer

    @Test func theSendKeyPolicyDiffersByPlatformAndBlankTextIsNotSent() {
        #expect(SendKeyPolicy.action(forReturn: .init(shift: false), on: .macOS) == .send)
        #expect(SendKeyPolicy.action(forReturn: .init(shift: true), on: .macOS) == .newline)
        #expect(SendKeyPolicy.action(forReturn: .init(shift: false), on: .iOS) == .newline)
        #expect(SendKeyPolicy.action(forReturn: .init(shift: true), on: .iOS) == .newline)
        #expect(!ComposerState(text: " \n\t ").canSend)
        #expect(!ComposerState(text: "").canSend)
        #expect(ComposerState(text: "hi").canSend)
    }

    @Test func theByteCounterShowsPast500AndSendingStopsPast548() {
        let at500 = ComposerState(text: String(repeating: "a", count: 500))
        #expect(at500.bytesLeft == nil && at500.canSend)
        let at501 = ComposerState(text: String(repeating: "a", count: 501))
        #expect(at501.bytesLeft == 47 && at501.canSend)
        let at548 = ComposerState(text: String(repeating: "a", count: 548))
        #expect(at548.bytesLeft == 0 && at548.canSend)
        let at549 = ComposerState(text: String(repeating: "a", count: 549))
        #expect(at549.bytesLeft == -1 && !at549.canSend)
        // bytes, not characters: 275 Cyrillic letters are 550 bytes
        #expect(!ComposerState(text: String(repeating: "я", count: 275)).canSend)
        #expect(ComposerState(text: String(repeating: "я", count: 274)).bytesLeft == 0)
    }

    @Test func aDraftPastAUDPAccountsLimitIsTooLongAndTheCounterShowsBeforeIt() {
        // Given the UDP limit (192), a 193-byte draft is too long and says by how much.
        let over = ComposerState(text: String(repeating: "a", count: udpTextLimitBytes + 1), limit: udpTextLimitBytes)
        #expect(over.isTooLong && !over.canSend && over.bytesLeft == -1)
        // Near the limit the counter is already there (it must not start at 500, past a limit of 192).
        let near = ComposerState(text: String(repeating: "a", count: 150), limit: udpTextLimitBytes)
        #expect(!near.isTooLong && near.canSend && near.bytesLeft == 42)
        // Far from it, no counter; and at the default limit nothing changes.
        #expect(ComposerState(text: String(repeating: "a", count: 100), limit: udpTextLimitBytes).bytesLeft == nil)
        #expect(!ComposerState(text: String(repeating: "a", count: 548)).isTooLong)
        #expect(ComposerState(text: String(repeating: "a", count: 549)).isTooLong)
    }

    // MARK: 4. header note and banner

    @Test func theHeaderNoteSaysAllEncryptedUnlessAnIncomingTextIsNot() {
        let ok = [msg("a", date(1)), msg("b", date(1), outgoing: true)]
        #expect(Conversation.note(for: ok) == .encrypted)
        #expect(Conversation.note(for: []) == .encrypted)
        #expect(Conversation.note(for: ok + [msg("plain", date(1), encrypted: false)]) == .notAllEncrypted)
        #expect(Conversation.note(for: ok + [msg("sys", date(1), encrypted: false, system: true)]) == .encrypted)
        #expect(Conversation.Note.encrypted.key == "conv.note.encrypted")
        #expect(Conversation.Note.notAllEncrypted.key == "conv.note.mixed")
    }

    @Test func aPendingKeyChangeChangesWhatTheScreenShows() {
        #expect(Conversation.banner(for: .unknown) == .none)
        #expect(Conversation.banner(for: .trusted(safetyNumber: "1")) == .none)
        #expect(Conversation.banner(for: .keyChanged(safetyNumber: "42 43")) == .keyChanged(safetyNumber: "42 43"))
    }

    @Test func theScreenShowsOneBannerPerPendingKeyChangeAndNoneOtherwise() {
        #expect(Conversation.banners(for: .unknown).isEmpty)
        #expect(Conversation.banners(for: .trusted(safetyNumber: "1")).isEmpty)
        #expect(Conversation.banners(for: .keyChanged(safetyNumber: "42 43")) == [.keyChanged(safetyNumber: "42 43")])    }

    @Test func anIncomingPlainTextInAChatWithEncryptedTextsShowsTheNotEncryptedMark() {
        let encrypted = msg("secret", date(1))
        let plain = msg("spoof", date(1), encrypted: false)
        #expect(!plain.encrypted)
        #expect(Conversation.showsUnencryptedMark(plain))
        #expect(!Conversation.showsUnencryptedMark(encrypted))
        #expect(!Conversation.showsUnencryptedMark(msg("mine", date(1), outgoing: true)))
        #expect(!Conversation.showsUnencryptedMark(msg("row", date(1), encrypted: false, system: true)))
    }

    @Test func eachKnownFailureReasonIsALocalisedKeyPresentInBothLanguages() throws {
        let known: [String: String] = [
            "queue full": "failure.queueFull", "no key bundle": "failure.noKeyBundle",
            "no session with the new key": "failure.noSession", "the phone stopped": "failure.phoneStopped",
            "the phone is not registered": "failure.notRegistered", "the message was refused": "failure.refused",
            "timeout": "failure.timeout", "invalidArgument": "failure.invalidArgument",
            "notRegistered": "failure.notRegistered", "stopped": "failure.phoneStopped",
        ]
        for (reason, key) in known {
            let failed = msg("x", date(1), outgoing: true, state: .failed, reason: reason)
            #expect(Conversation.failure(of: failed) == .key(key), "\(reason)")
            for language in ["en", "uk"] {
                let table = try #require(try StringsParity.load(table: "Chats", language: language, in: StringsParity.resources))
                #expect(table[key] != nil, "\(language) lacks \(key)")
            }
        }
        #expect(Conversation.failure(of: msg("x", date(1), outgoing: true, state: .failed, reason: "Busy Here")) == .raw("Busy Here"))
    }

    @Test func aRefusedKeyChangeDecisionShowsALocalisedNoteAndNothingElseDoes() throws {
        #expect(Conversation.keyChangeNote(for: nil) == nil)
        #expect(Conversation.keyChangeNote(for: "invalidArgument") == .key("conv.keychange.refused"))
        for language in ["en", "uk"] {
            let table = try #require(try StringsParity.load(table: "Chats", language: language, in: StringsParity.resources))
            #expect(table["conv.keychange.refused"] != nil, "\(language)")
            #expect(table["chat.undecryptable.many"] != nil, "\(language)")
            #expect(table["conv.unencrypted"] != nil, "\(language)")
        }
    }

    @Test func aCollapsedUndecryptableRowShowsItsCount() {
        let one = msg(ChatService.undecryptableText, date(1), system: true)
        let many = msg(ChatService.undecryptableText, date(1), system: true)
        many.repeatCount = 3
        #expect(Conversation.text(of: one) == .key("chat.undecryptable"))
        #expect(Conversation.text(of: many) == .keyCount("chat.undecryptable.many", 3))
    }

    @Test func everyKeyTheConversationUsesIsInBothLanguages() throws {
        let keys = ["chat.undecryptable", "conv.note.encrypted", "conv.note.mixed", "failure.keyChangePending",
                    "failure.endToEndOff", "failure.tooLong"]
        for language in ["en", "uk"] {
            let table = try #require(try StringsParity.load(table: "Chats", language: language, in: StringsParity.resources))
            for key in keys { #expect(table[key] != nil, "\(language) lacks \(key)") }
        }
    }
}
