import Foundation

/// `user@domain`: the key of an account's session, of its call row and of the dialer's choice.
public func accountKey(user: String, domain: String) -> AccountKey { "\(user)@\(domain)" }

/// The dialer's "Call from" choice, by account key (the Expo sample's `dialSession`).
public enum DialFrom {
    /// The key of the account the dialer calls from. With no choice: the first switched-on profile that has a
    /// session, else the first session. With a choice: the chosen account while it has a session, else the first
    /// session (not the first switched-on profile), as in the Expo sample; the choice is kept, so it applies
    /// again when that account comes back on. nil with no session.
    public static func key(chosen: AccountKey?, switchedOn: [AccountProfile], sessions: [AccountKey]) -> AccountKey? {
        let first = switchedOn.lazy.map { accountKey(user: $0.user, domain: $0.domain) }.first { sessions.contains($0) }
        let preferred = chosen ?? first
        return sessions.first { $0 == preferred } ?? sessions.first
    }

    /// The choice after `deleted` is removed from the account list: cleared when it was that account.
    public static func afterDeleting(_ deleted: AccountProfile, chosen: AccountKey?) -> AccountKey? {
        chosen == accountKey(user: deleted.user, domain: deleted.domain) ? nil : chosen
    }
}
