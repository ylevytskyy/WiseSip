import Foundation

public enum AccountRefusal: Equatable, Sendable {
    case ephemeralCLISession
    case callInProgress
    /// The profile's `user@domain` is another profile's.
    case duplicateAccount
}

public enum PhoneFollowUp: Equatable, Sendable {
    case none
    case reregister
    case unregister
}

public enum AccountDecision: Equatable, Sendable {
    case refuse(AccountRefusal)
    case apply(PhoneFollowUp)
}

/// The registration switches and the calls, seen by `RegistrationPolicy`.
public struct SwitchState: Equatable, Sendable {
    public var isEphemeralCLISession: Bool
    public var switchedOn: Set<UUID>
    /// Profiles whose account has a call.
    public var withCall: Set<UUID>

    public init(isEphemeralCLISession: Bool, switchedOn: Set<UUID>, withCall: Set<UUID>) {
        self.isEphemeralCLISession = isEphemeralCLISession
        self.switchedOn = switchedOn
        self.withCall = withCall
    }
}

public enum SwitchAction: Equatable, Sendable {
    case setRegister(UUID, on: Bool)
    /// A nil id is a new profile.
    case save(UUID?)
    case delete(UUID)
}

/// Decides what a switch, save, or delete does to the accounts, per account: only an account
/// with a call is protected.
public enum RegistrationPolicy {
    public static func decide(_ action: SwitchAction, in state: SwitchState) -> AccountDecision {
        guard !state.isEphemeralCLISession else { return .refuse(.ephemeralCLISession) }
        switch action {
        case .setRegister(let id, let on):
            if on { return .apply(.reregister) }
            return state.withCall.contains(id) ? .refuse(.callInProgress) : .apply(.unregister)
        case .save(let id):
            guard let id else { return .apply(.none) }
            if state.withCall.contains(id) { return .refuse(.callInProgress) }
            return .apply(state.switchedOn.contains(id) ? .reregister : .none)
        case .delete(let id):
            if state.withCall.contains(id) { return .refuse(.callInProgress) }
            return .apply(state.switchedOn.contains(id) ? .unregister : .none)
        }
    }

    public static func canModify(profileID: UUID?, in state: SwitchState) -> Bool {
        guard !state.isEphemeralCLISession else { return false }
        guard let profileID else { return true }
        return !state.withCall.contains(profileID)
    }
}
