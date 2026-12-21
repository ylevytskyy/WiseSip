import Foundation

/// The Core's text limit in UTF-8 bytes (a copy of `E2E_TEXT_MAX`; a live test locks it).
public let textLimitBytes = 548

public enum RegistrationState: Sendable, Equatable { case registering, registered, failed(String), stopped }

/// The identity of a call, made by the live adapter (slice 4.10 uses it).
public struct CallHandleID: Hashable, Sendable {
    public let rawValue: String
    public init(_ rawValue: String) { self.rawValue = rawValue }
}

public enum CallPhase: Sendable, Equatable { case ringing, connecting, active, ended(answered: Bool) }

/// What the app's services hear, mapped from the SDK's events by the live adapter.
public enum AppEvent: Sendable, Equatable {
    case registration(user: String, RegistrationState)
    case received(user: String, from: String, text: String, encrypted: Bool)
    case delivered(user: String, id: UInt64)
    case trusted(user: String, peer: String, safetyNumber: String)
    case keyChanged(user: String, peer: String, safetyNumber: String)
    case undecryptable(user: String, peer: String)
    case incoming(user: String, CallHandleID)
    case callChanged(user: String, CallHandleID, CallPhase)
}

public enum SendError: Error, Equatable {
    case failed(status: Int?, reason: String)
    case wrongState
    case invalidArgument
    case other(String)
}

@MainActor public protocol ChatBackend: AnyObject {
    /// Returns the receipt's id.
    func sendText(from user: String, to peer: String, text: String) async throws(SendError) -> UInt64
    func acceptIdentity(user: String, peer: String, safetyNumber: String) async throws
    func rejectIdentity(user: String, peer: String, safetyNumber: String) async throws
    func safetyNumber(user: String, peer: String) throws -> String
}

public enum PeerTrust: Equatable, Sendable {
    case unknown
    case trusted(safetyNumber: String)
    case keyChanged(safetyNumber: String)
}

/// Why the app itself refused a send; stored as the message's `failureReason`.
public enum SendRefusal: String, Error { case keyChangePending, endToEndOff, tooLong }
