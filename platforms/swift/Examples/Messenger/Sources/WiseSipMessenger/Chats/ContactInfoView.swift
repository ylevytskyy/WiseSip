import MessengerKit
import SwiftUI

/// Who a chat is with, the name the user gives them (shown wherever the app shows the peer) and the safety number of the peer's key, to compare outside the app (spec: "contact info shows the
/// safety number"). The number is known once an encrypted message has come or gone.
struct ContactInfoView: View {
    let target: ChatTarget

    @Environment(AppModel.self) private var model
    @Environment(ScreenRoute.self) private var route
    @State private var name = ""

    private var safetyNumber: String? {
        switch model.chat.trust(user: target.user, peer: target.peer) {
        case let .trusted(number), let .keyChanged(number): number
        case .unknown: nil
        }
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Label { Text(verbatim: target.peer).font(.headline) } icon: { Image(systemName: "person.crop.circle") }
                    TextField(text: $name) { Text("contact.name", tableName: "Chats") }
                        .autocorrectionDisabled()
                        .onSubmit(saveName)
                } footer: {
                    Text("contact.name.hint", tableName: "Chats")
                }
                Section {
                    if let number = safetyNumber {
                        Text(verbatim: number).font(.body.monospaced()).textSelection(.enabled)
                    } else {
                        Text("contact.none", tableName: "Chats").foregroundStyle(.secondary)
                    }
                } header: {
                    Text("contact.number", tableName: "Chats")
                } footer: {
                    Text("contact.hint", tableName: "Chats")
                }
            }
            .formStyle(.grouped)
            .onAppear { name = ChatStore(context: model.context).name(user: target.user, peer: target.peer) ?? "" }
            // However the sheet goes (Done, a swipe, Escape), the name is kept.
            .onDisappear(perform: saveName)
            .navigationTitle(Text("contact.title", tableName: "Chats"))
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button { route.showsContact = false } label: { Text("contact.done", tableName: "Chats") }
                }
            }
        }
        #if os(macOS)
        .frame(minWidth: 380, minHeight: 380)
        #endif
    }

    private func saveName() { model.chat.setName(name, user: target.user, peer: target.peer) }
}
