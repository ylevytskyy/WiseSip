import MessengerKit
import SwiftUI

/// The text field, the byte counter and the send button. The rules are `ComposerState` and `SendKeyPolicy`.
struct Composer: View {
    @Binding var text: String
    /// The most bytes the account takes (`ChatService.textLimit(user:)`).
    var limit = textLimitBytes
    let send: () -> Void

    private var state: ComposerState { ComposerState(text: text, limit: limit) }

    var body: some View {
        VStack(alignment: .trailing, spacing: 4) {
            if let left = state.bytesLeft {
                Text("conv.bytesleft", tableName: "Chats")
                    .hidden()
                    .overlay(alignment: .trailing) {
                        Text(String(format: String(localized: "conv.bytesleft", table: "Chats"), left))
                            .font(.caption)
                            .foregroundStyle(left < 0 ? Color.red : Color.secondary)
                    }
                    .frame(height: 14)
            }
            if state.isTooLong {
                Text("conv.toolong", tableName: "Chats")
                    .font(.caption)
                    .foregroundStyle(Color.red)
                    .accessibilityAddTraits(.isStaticText)
            }
            HStack(alignment: .bottom, spacing: 8) {
                field
                Button(action: send) {
                    Label { Text("conv.send", tableName: "Chats") } icon: { Image(systemName: "arrow.up.circle.fill") }
                        .labelStyle(.iconOnly)
                        .font(.title2)
                }
                .buttonStyle(.plain)
                .disabled(!state.canSend)
            }
        }
        .padding(8)
    }

    @ViewBuilder private var field: some View {
        let field = TextField(text: $text, axis: .vertical) { Text("conv.placeholder", tableName: "Chats") }
            .lineLimit(1...5)
            .textFieldStyle(.roundedBorder)
        #if os(macOS)
        field.onKeyPress(.return, phases: .down) { press in
            let action = SendKeyPolicy.action(forReturn: .init(shift: press.modifiers.contains(.shift)), on: .macOS)
            guard action == .send else { return .ignored }  // Shift-Return: the field adds the line
            if state.canSend { send() }
            return .handled
        }
        #else
        field  // iOS: Return adds a line; the button sends
        #endif
    }
}
