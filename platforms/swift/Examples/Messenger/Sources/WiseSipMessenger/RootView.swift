import MessengerKit
import SwiftUI

extension Navigation.Section {
    /// The key of the section's name in the Common table.
    var titleKey: LocalizedStringKey {
        switch self {
        case .chats: "tab.chats"
        case .calls: "tab.calls"
        case .settings: "tab.settings"
        }
    }

    /// The section's name, from the Common table (a Label's own text would look in Localizable, which the app has not).
    var label: some View {
        Label { Text(titleKey, tableName: "Common") } icon: { Image(systemName: symbol) }
    }

    var symbol: String {
        switch self {
        case .chats: "bubble.left.and.bubble.right"
        case .calls: "phone"
        case .settings: "gearshape"
        }
    }

    @MainActor @ViewBuilder var screen: some View {
        switch self {
        case .chats: ChatListView()
        case .calls: CallHistoryView()
        case .settings: SettingsView()
        }
    }
}

/// Tabs on a compact width; a split view otherwise and always on macOS (`Navigation.layout`).
struct RootView: View {
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(ScreenRoute.self) private var route

    private var sizeClass: UserInterfaceSizeClass? {
        #if os(macOS)
        .regular
        #else
        horizontalSizeClass
        #endif
    }

    var body: some View {
        switch Navigation.layout(horizontalSizeClass: sizeClass) {
        case .tabs:
            TabView(selection: Binding(get: { route.section }, set: { route.section = $0 })) {
                ForEach(Navigation.sections, id: \.self) { section in
                    NavigationStack { section.screen }
                        .tabItem { section.label }
                        .tag(section)
                }
            }
        case .split:
            NavigationSplitView {
                List(Navigation.sections, id: \.self, selection: Binding<Navigation.Section?>(
                    get: { route.section }, set: { if let section = $0 { route.section = section } })) { section in
                    section.label
                }
                .navigationSplitViewColumnWidth(min: 160, ideal: 200)
            } content: {
                route.section.screen
                    // Wide enough for a call row; the column's default is as narrow as the sidebar.
                    .navigationSplitViewColumnWidth(min: 300, ideal: 380, max: 520)
            } detail: {
                // The conversation of the selected chat (slice 4.9).
                Color.clear
            }
        }
    }
}
