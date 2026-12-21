import Foundation
import Observation
import SwiftData
import WiseSip

/// The one writer of `Chat` and `ChatMessage`. Trust and early deliveries live in memory only.
@MainActor @Observable public final class ChatService {
    /// The text a system row carries for an undecryptable message; the view localises it.
    public static let undecryptableText = "chat.undecryptable"

    private struct PeerKey: Hashable { let user: String; let peer: String }

    @ObservationIgnored private let backend: ChatBackend
    @ObservationIgnored private let context: ModelContext
    /// Observed, so a view that reads `trust(user:peer:)` is redrawn when a key changes or the user decides.
    /// What is held for the peer apart from pending key changes: `.unknown` or `.trusted`, never `.keyChanged`. It is
    /// also what a rejection or a refused decision goes back to (a rejection keeps the old identity).
    private var trusts: [PeerKey: PeerTrust] = [:]
    /// The safety numbers awaiting a decision per peer, oldest first (the Core holds one change per identity).
    private var pending: [PeerKey: [String]] = [:]
    /// Why the last decision for the peer was refused, until the next change or decision.
    private var failures: [PeerKey: String] = [:]
    /// Ids a `.delivered` named before the receipt brought them, per account.
    @ObservationIgnored private var earlyDelivered: [String: Set<UInt64>] = [:]

    public init(backend: ChatBackend, context: ModelContext) {
        self.backend = backend
        self.context = context
    }

    // MARK: Events

    public func handle(_ event: AppEvent) {
        switch event {
        case let .received(user, from, text, encrypted):
            let chat = chat(user: user, peer: from)
            chat.messages.append(ChatMessage(outgoing: false, text: text, state: .sent, encrypted: encrypted))
            chat.lastActivity = Date()
            chat.unread += 1
            persist()
        case let .delivered(user, id):
            if !markDelivered(user: user, id: id) { earlyDelivered[user, default: []].insert(id) }
        case let .trusted(user, peer, number):
            let key = PeerKey(user: user, peer: peer)
            if pending[key] == nil { trusts[key] = .trusted(safetyNumber: number) }  // only the user's decision lifts a pending change
        case let .keyChanged(user, peer, number):
            let key = PeerKey(user: user, peer: peer)
            if pending[key]?.contains(number) != true { pending[key, default: []].append(number) }
            failures[key] = nil
        case let .undecryptable(user, peer):
            // A peer with no chat gets none (a stranger could otherwise fill the list); a known peer gets one row
            // that counts the events and keeps the last time.
            guard let chat = existingChat(user: user, peer: peer) else { break }
            let now = Date()
            if let row = chat.messages.first(where: { $0.isSystem && $0.text == Self.undecryptableText }) {
                row.repeatCount += 1
                row.date = now
            } else {
                chat.messages.append(ChatMessage(outgoing: false, text: Self.undecryptableText, state: .sent, isSystem: true))
            }
            chat.lastActivity = now
            persist()
        case .registration, .incoming, .callChanged:
            break
        }
    }

    // MARK: Sending

    /// The most bytes a text may have on the account: less on a UDP account (the request must stay within 1300 bytes).
    public func textLimit(user: String) -> Int {
        let descriptor = FetchDescriptor<AccountProfile>(predicate: #Predicate { $0.user == user })
        let udp = (try? context.fetch(descriptor))?.first?.transportRaw == FormTransport.udp.rawValue
        return udp ? udpTextLimitBytes : textLimitBytes
    }

    public func send(_ text: String, to peer: String, from user: String) async {
        let chat = chat(user: user, peer: peer)
        let message = ChatMessage(outgoing: true, text: text, state: .sending)
        chat.messages.append(message)
        chat.lastActivity = message.date
        persist()
        await deliver(message, user: user, peer: peer)
    }

    public func retry(_ message: ChatMessage) async {
        guard message.outgoing, !message.isSystem, message.state == .failed,
              let chat = chats().first(where: { $0.messages.contains { $0 === message } }) else { return }
        message.state = .sending
        message.coreID = nil
        message.failureReason = nil
        persist()
        await deliver(message, user: chat.accountUser, peer: chat.peer)
    }

    private func deliver(_ message: ChatMessage, user: String, peer: String) async {
        let limit = textLimit(user: user)
        if message.text.utf8.count > limit { return fail(message, SendRefusal.tooLong.rawValue) }
        switch trust(user: user, peer: peer) {
        case .keyChanged: return fail(message, SendRefusal.keyChangePending.rawValue)
        case .unknown, .trusted: break
        }
        do {
            let id = try await backend.sendText(from: user, to: peer, text: message.text)
            message.coreID = id
            message.state = .sent
            if earlyDelivered[user]?.remove(id) != nil { message.state = .delivered }
        } catch {
            switch error {
            case let .failed(_, reason): fail(message, reason)
            case .wrongState:
                // A pending key change was refused before the call, so any wrong state means the account has no E2E.
                fail(message, SendRefusal.endToEndOff.rawValue)
            case .invalidArgument:
                // On a UDP account the Core also refuses a text whose request, with long names, would pass 1300 bytes.
                fail(message, limit < textLimitBytes ? SendRefusal.tooLong.rawValue : "invalidArgument")
            case let .other(reason): fail(message, reason)
            }
            return
        }
        persist()
    }

    private func fail(_ message: ChatMessage, _ reason: String) {
        message.state = .failed
        message.failureReason = reason
        persist()
    }

    /// Drops what is held in memory for a removed account: its early deliveries and trust entries. A user added again
    /// later starts clean (an old early id must not mark a new message delivered).
    public func forget(user: String) {
        earlyDelivered[user] = nil
        for key in trusts.keys where key.user == user { trusts[key] = nil }
        for key in pending.keys where key.user == user { pending[key] = nil }
        for key in failures.keys where key.user == user { failures[key] = nil }
    }

    // MARK: Trust

    /// The newest pending key change if there is one, else what is held.
    public func trust(user: String, peer: String) -> PeerTrust {
        let key = PeerKey(user: user, peer: peer)
        if let number = pending[key]?.last { return .keyChanged(safetyNumber: number) }
        return trusts[key] ?? .unknown
    }

    /// Every safety number awaiting a decision for the peer, oldest first.
    public func pendingKeyChanges(user: String, peer: String) -> [String] { pending[PeerKey(user: user, peer: peer)] ?? [] }

    /// Why the last decision for the peer was refused (the Core had no such change), nil when none was.
    public func keyChangeFailure(user: String, peer: String) -> String? { failures[PeerKey(user: user, peer: peer)] }

    /// Accepts one pending key change: `safetyNumber`, or the newest when nil. Older ones stay pending.
    public func acceptKeyChange(user: String, peer: String, safetyNumber: String? = nil) async throws {
        try await decide(user: user, peer: peer, number: safetyNumber, accept: true)
    }

    /// Rejects one pending key change: `safetyNumber`, or the newest when nil. The old identity stays trusted.
    public func rejectKeyChange(user: String, peer: String, safetyNumber: String? = nil) async throws {
        try await decide(user: user, peer: peer, number: safetyNumber, accept: false)
    }

    private func decide(user: String, peer: String, number: String?, accept: Bool) async throws {
        let key = PeerKey(user: user, peer: peer)
        guard let list = pending[key], let number = number ?? list.last, list.contains(number) else { return }
        do {
            if accept {
                try await backend.acceptIdentity(user: user, peer: peer, safetyNumber: number)
            } else {
                try await backend.rejectIdentity(user: user, peer: peer, safetyNumber: number)
            }
        } catch {
            // The Core has no such change (a failed accept spends it): the app must not keep blocking the peer.
            guard Self.isInvalidArgument(error) else { throw error }
            let rest = list.filter { $0 != number }
            pending[key] = rest.isEmpty ? nil : rest  // the Core may still hold the others
            failures[key] = "invalidArgument"
            return
        }
        failures[key] = nil
        if accept { trusts[key] = .trusted(safetyNumber: number) }
        let rest = list.filter { $0 != number }
        pending[key] = rest.isEmpty ? nil : rest
    }

    private static func isInvalidArgument(_ error: any Error) -> Bool {
        if let error = error as? PhoneError, case .invalidArgument = error { return true }
        if let error = error as? SendError, case .invalidArgument = error { return true }
        return false
    }

    // MARK: Reading

    public func markRead(_ chat: Chat) {
        chat.unread = 0
        persist()
    }

    // MARK: Contact

    /// Names the peer for the account (a chat is made when there is none yet); a blank name clears it.
    public func setName(_ name: String, user: String, peer: String) {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let new = trimmed.isEmpty ? nil : trimmed
        guard existingChat(user: user, peer: peer)?.name != new else { return }
        chat(user: user, peer: peer).name = new
        persist()
    }

    // MARK: Store

    private func chats() -> [Chat] { (try? context.fetch(FetchDescriptor<Chat>())) ?? [] }

    private func existingChat(user: String, peer: String) -> Chat? {
        let descriptor = FetchDescriptor<Chat>(predicate: #Predicate { $0.accountUser == user && $0.peer == peer })
        return (try? context.fetch(descriptor))?.first
    }

    private func chat(user: String, peer: String) -> Chat {
        if let found = existingChat(user: user, peer: peer) { return found }
        let created = Chat(accountUser: user, peer: peer)
        context.insert(created)
        return created
    }

    /// Applies a delivery to a `sent` message of the account; false when there is none to change.
    private func markDelivered(user: String, id: UInt64) -> Bool {
        let sent = chats().filter { $0.accountUser == user }.flatMap(\.messages)
            .filter { $0.coreID == id && $0.state == .sent }
        guard !sent.isEmpty else { return false }
        for message in sent { message.state = .delivered }
        persist()
        return true
    }

    private func persist() { try? context.save() }
}
