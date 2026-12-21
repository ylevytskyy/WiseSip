#if os(macOS)
import AppKit
import SwiftUI

/// The app's windows for the screenshots. The gate captures a window with the system's `screencapture -l <window number>`
/// (it needs Screen Recording permission, and shows the video layer of a call and the sidebar); this finds the window
/// and gives the main one the size every picture of a run has. The window's own drawing (`cacheDisplay`, as the demo's
/// `--window-png`) was tried and left out: it has no sidebar and ignores a dark appearance.
@MainActor enum WindowCapture {
    /// The size the main window is given before it is captured, so the pictures of one run have one size.
    static let mainContentSize = NSSize(width: 1100, height: 760)

    private static func isCallWindow(_ window: NSWindow) -> Bool {
        window.title == String(localized: "calls.window", table: "Calls")
    }

    static var callWindow: NSWindow? { NSApp.windows.first { $0.isVisible && isCallWindow($0) } }

    /// The window of the chats, calls and settings: the visible one that is not the call window.
    static var mainWindow: NSWindow? {
        NSApp.windows.first { $0.isVisible && !isCallWindow($0) && $0.contentView != nil && $0.canBecomeMain }
    }

    /// Brings the window onto the Space the user is in, also over another app's full screen, without taking the focus.
    /// On a Space that is not shown `screencapture` still takes a plain window but refuses one that has a sheet (the
    /// safety number): "could not create image from window". Only an accessory app's window goes over another app's full
    /// screen once it has been on a Space, so the app becomes one (no Dock icon; the windows look the same).
    static func showOnEverySpace(_ window: NSWindow) {
        NSApp.setActivationPolicy(.accessory)
        window.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        window.orderFrontRegardless()
    }

    /// Gives the main window its size for the pictures and returns it (nil when it has no window).
    static func sizedMainWindow() -> NSWindow? {
        guard let window = mainWindow else { return nil }
        window.setContentSize(mainContentSize)
        window.contentView?.layoutSubtreeIfNeeded()
        return window
    }
}
#endif
