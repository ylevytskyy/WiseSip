import SwiftUI
import Testing
@testable import MessengerKit

@Suite struct NavigationTests {
    @Test func compactWidthIsTabsWithChatsCallsSettingsInThatOrder() {
        #expect(Navigation.layout(horizontalSizeClass: .compact) == .tabs)
        #expect(Navigation.sections == [.chats, .calls, .settings])
    }

    @Test func regularWidthIsSplit() {
        #expect(Navigation.layout(horizontalSizeClass: .regular) == .split)
    }

    @Test func noSizeClassIsSplit() {
        // macOS reports no size class.
        #expect(Navigation.layout(horizontalSizeClass: nil) == .split)
    }
}
