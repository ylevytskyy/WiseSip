import SwiftUI
import WiseSipDemoKit

struct ContentView: View {
    @Bindable var model: PhoneModel
    @Environment(\.theme) private var theme

    private var isIncoming: Bool { model.board.ringing != nil }

    var body: some View {
        HStack(spacing: 0) {
            if model.showSidebar {
                SidebarView(model: model)
                    .frame(width: 272)
                    .overlay(alignment: .trailing) { Rectangle().fill(theme.hairline).frame(width: 1) }
                    .transition(.move(edge: .leading))
            }
            StageView(model: model)
                .frame(minWidth: 440, maxWidth: .infinity, maxHeight: .infinity)
            if model.showInspector {
                InspectorView(model: model)
                    .frame(width: 288)
                    .overlay(alignment: .leading) { Rectangle().fill(theme.hairline).frame(width: 1) }
                    .transition(.move(edge: .trailing))
            }
        }
        // Nothing under a ringing call keeps the keyboard: Return answers and Escape declines.
        .disabled(isIncoming)
        .overlay {
            if let row = model.board.ringing {
                IncomingCallOverlay(model: model, key: row.id, from: row.peer, account: row.accountLabel, video: row.video)
                    .transition(.opacity)
            }
        }
        .animation(.smooth(duration: 0.3), value: model.board.ringing?.id)
        .animation(.smooth(duration: 0.3), value: model.isRegistered)
        .ignoresSafeArea()
        .background(theme.stage)
    }
}
