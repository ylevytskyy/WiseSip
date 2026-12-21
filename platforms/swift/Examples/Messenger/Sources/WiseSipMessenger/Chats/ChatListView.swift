import MessengerKit
import SwiftData
import SwiftUI

/// The chat list: search, unread badges, a new-chat sheet. Picking a chat marks it read and pushes its
/// `ChatTarget` to `ConversationView`.
struct ChatListView: View {
    @Environment(AppModel.self) private var model
    @Environment(ScreenRoute.self) private var route
    @Environment(\.modelContext) private var context
    @Environment(\.calendar) private var calendar
    @Environment(\.locale) private var locale
    /// Observed so the list refreshes when a chat is added or changes; the rows come from `ChatList`.
    @Query(sort: \Chat.lastActivity, order: .reverse) private var chats: [Chat]
    @State private var search = ""
    @State private var showsNewChat = false

    private var list: ChatList {
        ChatList(store: ChatStore(context: context), calendar: calendar, locale: locale,
                 yesterday: String(localized: "list.yesterday", table: "Chats", locale: locale))
    }

    private var rows: [ChatRow] { (try? list.rows(matching: search)) ?? [] }

    var body: some View {
        // No stack of its own: RootView puts this screen in a NavigationStack (tabs) or a split-view column.
        content
            .navigationTitle(Text("chats.title", tableName: "Chats"))
            .searchable(text: $search, prompt: Text("list.search", tableName: "Chats"))
            .toolbar {
                ToolbarItem {
                    Button { showsNewChat = true } label: {
                        Label { Text("list.new", tableName: "Chats") } icon: { Image(systemName: "square.and.pencil") }
                    }
                }
            }
            .navigationDestination(item: Binding(get: { route.chat }, set: { route.chat = $0 })) { ConversationView(target: $0) }
            .sheet(isPresented: $showsNewChat) {
                NewChatView { open($0) }
            }
    }

    @ViewBuilder private var content: some View {
        let rows = rows
        if rows.isEmpty {
            ContentUnavailableView {
                Label { Text(chats.isEmpty ? "list.empty" : "list.noresults", tableName: "Chats") }
                    icon: { Image(systemName: "bubble.left.and.bubble.right") }
            } description: {
                if chats.isEmpty { Text("list.empty.hint", tableName: "Chats") }
            }
        } else {
            List(rows) { row in
                Button { open(row.target) } label: { ChatRowView(row: row) }
                    .buttonStyle(.plain)
            }
        }
    }

    /// Selecting a chat: mark it read, then show it.
    private func open(_ target: ChatTarget) {
        if let chat = chats.first(where: { $0.accountUser == target.user && $0.peer == target.peer }) {
            model.chat.markRead(chat)
        }
        route.chat = target
    }
}

private struct ChatRowView: View {
    let row: ChatRow

    var body: some View {
        HStack(alignment: .top) {
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: row.title).font(.headline).lineLimit(1)
                Text(verbatim: row.lastMessage).font(.subheadline).foregroundStyle(.secondary).lineLimit(1)
            }
            Spacer()
            VStack(alignment: .trailing, spacing: 4) {
                Text(verbatim: row.time).font(.caption).foregroundStyle(.secondary)
                if let badge = row.badge {
                    Text(verbatim: String(badge))
                        .font(.caption2.bold()).foregroundStyle(.white)
                        .padding(.horizontal, 6).padding(.vertical, 2)
                        .background(Capsule().fill(Color.accentColor))
                }
            }
        }
        .contentShape(Rectangle())
    }
}
