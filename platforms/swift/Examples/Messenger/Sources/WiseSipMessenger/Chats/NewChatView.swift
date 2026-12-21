import MessengerKit
import SwiftData
import SwiftUI

/// The new-chat sheet: an account, a number or address. `onOpen` gets the target to show (an existing chat or a
/// new one, which the first message creates).
struct NewChatView: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.modelContext) private var context
    @Query(sort: \AccountProfile.user) private var profiles: [AccountProfile]
    @State private var user = ""
    @State private var input = ""
    @State private var refusal: NewChatRefusal?
    let onOpen: (ChatTarget) -> Void

    private var account: String { profiles.contains { $0.user == user } ? user : (profiles.first?.user ?? "") }

    var body: some View {
        NavigationStack {
            Form {
                if profiles.isEmpty {
                    Text("newchat.noaccount", tableName: "Chats").foregroundStyle(.secondary)
                } else {
                    if profiles.count > 1 {
                        Picker(selection: $user) {
                            ForEach(profiles) { Text(verbatim: $0.user).tag($0.user) }
                        } label: { Text("newchat.account", tableName: "Chats") }
                    }
                    TextField(text: $input) { Text("newchat.peer", tableName: "Chats") }
                        .autocorrectionDisabled()
                        #if os(iOS)
                        .textInputAutocapitalization(.never)
                        .keyboardType(.URL)
                        #endif
                        .onSubmit(start)
                    if let refusal {
                        Text(LocalizedStringKey(refusal.key), tableName: "Chats").foregroundStyle(.red)
                    }
                }
            }
            .formStyle(.grouped)
            .navigationTitle(Text("newchat.title", tableName: "Chats"))
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button { dismiss() } label: { Text("newchat.cancel", tableName: "Chats") }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(action: start) { Text("newchat.start", tableName: "Chats") }.disabled(profiles.isEmpty)
                }
            }
        }
        #if os(macOS)
        .frame(minWidth: 360, minHeight: 200)
        #endif
    }

    private func start() {
        let list = ChatList(store: ChatStore(context: context))
        switch list.resolve(input, user: account) {
        case let .success(resolution):
            dismiss()
            onOpen(resolution.target)
        case let .failure(reason):
            refusal = reason
        }
    }
}
