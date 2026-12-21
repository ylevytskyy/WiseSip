/// What `Phone.register` throws when the registration does not come: the status and reason the Core gave.
public struct RegistrationFailure: Error, Sendable, Equatable {
    /// The registrar's refusal; nil when there is none (the registration was lost, or the phone stopped).
    public let status: Int?
    public let reason: String
}
