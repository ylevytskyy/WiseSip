import Foundation
import WiseSip

/// A saved SIP account configuration in the sample app; its register switch says whether it is registered.
public struct AccountProfile: Identifiable, Codable, Equatable, Sendable {
    public let id: UUID
    public var label: String
    public var user: String
    public var domain: String
    public var port: UInt16
    public var transport: Phone.Transport
    public var outboundProxy: String?
    /// The register switch: the account is registered while it is on, and again at launch.
    public var register: Bool

    private enum CodingKeys: String, CodingKey {
        case id, label, user, domain, port, transport, outboundProxy, register, autoRegister
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(UUID.self, forKey: .id)
        label = try c.decode(String.self, forKey: .label)
        user = try c.decode(String.self, forKey: .user)
        domain = try c.decode(String.self, forKey: .domain)
        port = try c.decode(UInt16.self, forKey: .port)
        transport = try c.decode(Phone.Transport.self, forKey: .transport)
        outboundProxy = try c.decodeIfPresent(String.self, forKey: .outboundProxy)
        register =
            try c.decodeIfPresent(Bool.self, forKey: .register)
            ?? c.decodeIfPresent(Bool.self, forKey: .autoRegister) ?? false
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(id, forKey: .id)
        try c.encode(label, forKey: .label)
        try c.encode(user, forKey: .user)
        try c.encode(domain, forKey: .domain)
        try c.encode(port, forKey: .port)
        try c.encode(transport, forKey: .transport)
        try c.encodeIfPresent(outboundProxy, forKey: .outboundProxy)
        try c.encode(register, forKey: .register)
        // Older builds read this key.
        try c.encode(register, forKey: .autoRegister)
    }

    public init(
        id: UUID = UUID(),
        label: String = "",
        user: String,
        domain: String,
        port: UInt16 = 5060,
        transport: Phone.Transport = .udp,
        outboundProxy: String? = nil,
        register: Bool = false
    ) {
        self.id = id
        self.label = label
        self.user = user
        self.domain = domain
        self.port = port
        self.transport = transport
        self.outboundProxy = outboundProxy
        self.register = register
    }

    public var displayName: String {
        let trimmed = label.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? "\(user)@\(domain)" : trimmed
    }

    public func makePhoneAccount(password: String) -> Phone.Account {
        Phone.Account(
            user: user,
            password: password,
            domain: domain,
            port: port,
            transport: transport,
            outboundProxy: outboundProxy
        )
    }
}

public enum AccountValidationError: Error, Equatable, Sendable {
    case emptyUser
    case emptyDomain
    case invalidPort
}

public struct AccountValidationFailure: Error, Equatable, Sendable {
    public let errors: [AccountValidationError]

    public init(errors: [AccountValidationError]) {
        self.errors = errors
    }
}

/// Editable form state for creating or modifying an `AccountProfile`.
public struct AccountDraft: Equatable, Sendable {
    public var id: UUID?
    public var label: String
    public var user: String
    public var password: String
    public var domain: String
    public var portText: String
    public var transport: Phone.Transport
    public var outboundProxyText: String
    public var register: Bool

    public init(
        id: UUID? = nil,
        label: String = "",
        user: String = "",
        password: String = "",
        domain: String = "",
        portText: String = "5060",
        transport: Phone.Transport = .udp,
        outboundProxyText: String = "",
        register: Bool = false
    ) {
        self.id = id
        self.label = label
        self.user = user
        self.password = password
        self.domain = domain
        self.portText = portText
        self.transport = transport
        self.outboundProxyText = outboundProxyText
        self.register = register
    }

    public init(profile: AccountProfile, password: String = "") {
        self.id = profile.id
        self.label = profile.label
        self.user = profile.user
        self.password = password
        self.domain = profile.domain
        self.portText = String(profile.port)
        self.transport = profile.transport
        self.outboundProxyText = profile.outboundProxy ?? ""
        self.register = profile.register
    }

    public func validate() -> Result<(AccountProfile, String), AccountValidationFailure> {
        let trimmedUser = user.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedDomain = domain.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedPort = portText.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedLabel = label.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedProxy = outboundProxyText.trimmingCharacters(in: .whitespacesAndNewlines)

        var errors: [AccountValidationError] = []
        if trimmedUser.isEmpty {
            errors.append(.emptyUser)
        }
        if trimmedDomain.isEmpty {
            errors.append(.emptyDomain)
        }
        let parsedPort: UInt16?
        if let port = UInt16(trimmedPort), port >= 1 {
            parsedPort = port
        } else {
            parsedPort = nil
            errors.append(.invalidPort)
        }

        if !errors.isEmpty {
            return .failure(AccountValidationFailure(errors: errors))
        }

        let profile = AccountProfile(
            id: id ?? UUID(),
            label: trimmedLabel,
            user: trimmedUser,
            domain: trimmedDomain,
            port: parsedPort!,
            transport: transport,
            outboundProxy: trimmedProxy.isEmpty ? nil : trimmedProxy,
            register: register
        )
        return .success((profile, password))
    }
}
