import Observation

/// Which screen the app shows, as the `open` and `screen` steps of a script set it. The views read it (an automated run
/// and a person both end on the same screens); a launch without a script never changes it.
@MainActor @Observable public final class ScreenRoute {
    /// The section of the tab bar (or the sidebar).
    public var section: Navigation.Section = .chats
    /// The conversation on show, if any.
    public var chat: ChatTarget?
    /// The contact screen (peer and safety number) of `chat` is up.
    public var showsContact = false

    public init() {}

    /// Applies a navigation step for the account `user`. False, and nothing changes, for a step that is not navigation and
    /// for `conversation` and `contact` while no chat is open.
    @discardableResult
    public func apply(_ step: ScriptStep, user: String) -> Bool {
        switch step {
        case let .open(peer):
            section = .chats
            chat = ChatTarget(user: user, peer: peer)
            showsContact = false
        case let .screen(screen):
            switch screen {
            case .chats:
                section = .chats
                chat = nil
                showsContact = false
            case .calls:
                section = .calls
                chat = nil
                showsContact = false
            case .conversation:
                guard chat != nil else { return false }
                section = .chats
                showsContact = false
            case .contact:
                guard chat != nil else { return false }
                section = .chats
                showsContact = true
            }
        default:
            return false
        }
        return true
    }
}
