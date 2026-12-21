import Foundation
import SwiftData

/// Read queries over the app's store.
@MainActor public struct ChatStore {
    private let context: ModelContext

    public init(context: ModelContext) { self.context = context }

    /// Chats whose peer, name or any message text contains `search` (case-insensitive), newest activity first.
    /// An empty (or blank) search returns all chats.
    public func chats(matching search: String) throws -> [Chat] {
        let all = try context.fetch(FetchDescriptor<Chat>(sortBy: [SortDescriptor(\.lastActivity, order: .reverse)]))
        let needle = search.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !needle.isEmpty else { return all }
        return all.filter { chat in
            chat.peer.localizedCaseInsensitiveContains(needle)
                || chat.title.localizedCaseInsensitiveContains(needle)
                || chat.messages.contains { $0.text.localizedCaseInsensitiveContains(needle) }
        }
    }

    /// The name the account's user gave the peer; nil when there is none.
    public func name(user: String, peer: String) -> String? {
        let descriptor = FetchDescriptor<Chat>(predicate: #Predicate { $0.accountUser == user && $0.peer == peer })
        return (try? context.fetch(descriptor))?.first?.name
    }

    /// The call log, newest first.
    public func calls() throws -> [CallRecord] {
        try context.fetch(FetchDescriptor<CallRecord>(sortBy: [SortDescriptor(\.start, order: .reverse)]))
    }
}
