import Foundation
import SwiftUI

public enum Appearance: String, CaseIterable, Sendable {
    case system, light, dark

    /// The override applied with `preferredColorScheme`; nil follows the system.
    public var colorScheme: ColorScheme? {
        switch self {
        case .system: nil
        case .light: .light
        case .dark: .dark
        }
    }
}

/// The appearance choice, kept in `UserDefaults` so it survives a restart.
public struct AppearanceStore {
    public static let key = "appearance"
    private let defaults: UserDefaults

    public init(defaults: UserDefaults = .standard) { self.defaults = defaults }

    /// An unknown stored value reads as `.system`.
    public var appearance: Appearance {
        get { defaults.string(forKey: Self.key).flatMap(Appearance.init(rawValue:)) ?? .system }
        nonmutating set { defaults.set(newValue.rawValue, forKey: Self.key) }
    }
}

public enum FormTransport: String, CaseIterable, Sendable {
    case tls, tcp, udp

    public var defaultPort: UInt16 { self == .tls ? 5061 : 5060 }
}

public enum AccountFormError: Error, Equatable, Sendable {
    case emptyUser, emptyDomain, emptyPassword, badPort, duplicateUser
}

/// The account editor's state: defaults, validation and the copy to and from an `AccountProfile`.
public struct AccountForm: Equatable, Sendable {
    public var user: String
    public var domain: String
    public var password: String
    public var portText: String
    public private(set) var transport: FormTransport
    public var caFileName: String?
    public var registers: Bool
    public var profileName: String

    /// A new form: TLS on 5061, registering.
    public init(user: String = "", domain: String = "", password: String = "") {
        self.user = user
        self.domain = domain
        self.password = password
        transport = .tls
        portText = String(FormTransport.tls.defaultPort)
        caFileName = nil
        registers = true
        profileName = ""
    }

    /// Editing: the form holds the profile's own settings, port included.
    public init(profile: AccountProfile, password: String = "") {
        user = profile.user
        domain = profile.domain
        self.password = password
        transport = FormTransport(rawValue: profile.transportRaw) ?? .tls
        portText = String(profile.port)
        caFileName = profile.caFileName
        registers = profile.registers
        profileName = profile.profileName
    }

    /// Changes the transport; the port follows when it was still the old transport's default.
    public mutating func setTransport(_ new: FormTransport) {
        if portText == String(transport.defaultPort) { portText = String(new.defaultPort) }
        transport = new
    }

    /// UDP is not recommended for chat (a large encrypted text can pass what a datagram carries).
    public var showsUDPWarning: Bool { transport == .udp }

    public var port: UInt16? {
        guard let value = UInt16(portText.trimmingCharacters(in: .whitespaces)), value > 0 else { return nil }
        return value
    }

    /// The first thing wrong with the form, or nil. `otherUsers`: the users of the other stored accounts (every domain);
    /// a profile and its secrets are keyed by user alone, so the same user twice is refused.
    public func validate(otherUsers: Set<String> = []) -> AccountFormError? {
        if user.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return .emptyUser }
        if domain.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return .emptyDomain }
        if port == nil { return .badPort }
        if password.isEmpty { return .emptyPassword }
        if otherUsers.contains(user.trimmingCharacters(in: .whitespacesAndNewlines)) { return .duplicateUser }
        return nil
    }

    /// Copies the form's fields to `profile` (the form must be valid).
    public func apply(to profile: AccountProfile) {
        profile.user = user.trimmingCharacters(in: .whitespacesAndNewlines)
        profile.domain = domain.trimmingCharacters(in: .whitespacesAndNewlines)
        profile.port = port ?? transport.defaultPort
        profile.transportRaw = transport.rawValue
        profile.caFileName = caFileName
        profile.registers = registers
        profile.profileName = profileName
    }

    public func makeProfile() -> AccountProfile {
        let profile = AccountProfile(user: "", domain: "", port: 0, transportRaw: "")
        apply(to: profile)
        return profile
    }
}

/// Copies a picked CA file into the data directory, where `AccountService`'s `caDirectory` finds it by name.
public enum CAImport {
    /// Returns the stored file name: the source's own, or with a number before the extension when that name is taken.
    public static func copy(_ source: URL, to directory: URL) throws -> String {
        let fm = FileManager.default
        let scoped = source.startAccessingSecurityScopedResource()
        defer { if scoped { source.stopAccessingSecurityScopedResource() } }
        let base = source.deletingPathExtension().lastPathComponent
        let ext = source.pathExtension
        var name = source.lastPathComponent
        var n = 1
        while fm.fileExists(atPath: directory.appendingPathComponent(name).path) {
            n += 1
            name = ext.isEmpty ? "\(base) \(n)" : "\(base) \(n).\(ext)"
        }
        try fm.copyItem(at: source, to: directory.appendingPathComponent(name))
        return name
    }
}
