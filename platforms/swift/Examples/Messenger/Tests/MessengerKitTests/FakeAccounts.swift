import Foundation
import WiseSip
@testable import MessengerKit

/// A scripted `AccountsControlling`: records what the service asked of the SDK, in order.
@MainActor final class FakeAccounts: AccountsControlling {
    struct Added { var account: Phone.Account; var key: Data; var state: Data?; var save: @Sendable (Data) -> Void }

    var added: [Added] = []
    var removed: [String] = []
    /// "add:<user>@<domain>" and "remove:<user>", in the order they happened.
    var log: [String] = []
    var addError: Error?
    /// Runs inside `remove`, before it returns.
    var duringRemove: (@MainActor () -> Void)?

    func add(_ account: Phone.Account, endToEndKey: Data, state: Data?, save: @escaping @Sendable (Data) -> Void) async throws {
        if let addError { throw addError }
        added.append(Added(account: account, key: endToEndKey, state: state, save: save))
        log.append("add:\(account.user)@\(account.domain)")
    }

    /// Awaited inside `remove`, so a test can act while a remove is in flight.
    var suspendRemove: (@MainActor () async -> Void)?

    func remove(user: String) async {
        duringRemove?()
        let hook = suspendRemove
        suspendRemove = nil // runs once, so a remove started inside it does not run it again
        await hook?()
        removed.append(user)
        log.append("remove:\(user)")
    }
}
