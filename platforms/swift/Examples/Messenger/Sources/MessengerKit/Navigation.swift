import SwiftUI

/// How the app lays out its three sections: a tab bar on a compact width, a split view otherwise (regular widths
/// and macOS, which has no size class).
public enum Navigation {
    public enum Layout: Equatable, Sendable {
        /// Compact: a tab bar with `Navigation.sections`.
        case tabs
        /// Regular and macOS: chat list | conversation, with a sidebar switch for Calls and Settings.
        case split
    }

    public enum Section: String, CaseIterable, Sendable {
        case chats, calls, settings
    }

    /// The sections, in the order of the tab bar and of the sidebar switch.
    public static let sections: [Section] = [.chats, .calls, .settings]

    public static func layout(horizontalSizeClass: UserInterfaceSizeClass?) -> Layout {
        horizontalSizeClass == .compact ? .tabs : .split
    }
}
