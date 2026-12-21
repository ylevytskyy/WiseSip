import Foundation
@testable import MessengerKit

/// A scripted `ChatBackend`: each send takes the next outcome (default: a fresh id counting from 7).
@MainActor final class FakeChatBackend: ChatBackend {
    struct Sent: Equatable { var user: String; var peer: String; var text: String }

    var outcomes: [Result<UInt64, SendError>] = []
    var sent: [Sent] = []
    var accepted: [String] = []
    var rejected: [String] = []
    /// When set, `acceptIdentity` and `rejectIdentity` throw it (after nothing is recorded).
    var decisionError: (any Error)?
    /// Runs inside `sendText`, before it returns (an event that overtakes the receipt).
    var duringSend: (@MainActor () -> Void)?
    private var nextID: UInt64 = 7

    func sendText(from user: String, to peer: String, text: String) async throws(SendError) -> UInt64 {
        sent.append(Sent(user: user, peer: peer, text: text))
        duringSend?()
        if !outcomes.isEmpty { return try outcomes.removeFirst().get() }
        defer { nextID += 1 }
        return nextID
    }

    func acceptIdentity(user: String, peer: String, safetyNumber: String) async throws {
        if let decisionError { throw decisionError }
        accepted.append(safetyNumber)
    }
    func rejectIdentity(user: String, peer: String, safetyNumber: String) async throws {
        if let decisionError { throw decisionError }
        rejected.append(safetyNumber)
    }
    func safetyNumber(user: String, peer: String) throws -> String { "00000" }
}
