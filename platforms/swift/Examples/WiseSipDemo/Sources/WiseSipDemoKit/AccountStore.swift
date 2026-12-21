import Foundation
import Observation
import WiseSip

/// Abstraction over secret storage (Keychain in the app, in-memory fake in tests).
public protocol SecretStore: Sendable {
    func load(account: String) throws -> String?
    func save(_ secret: String, account: String) throws
    func delete(account: String) throws
}

/// A `SecretStore` that keeps secrets in memory only (ephemeral CLI sessions and tests).
public final class InMemorySecretStore: SecretStore, @unchecked Sendable {
    private let lock = NSLock()
    private var storage: [String: String]

    public init(_ initial: [String: String] = [:]) {
        storage = initial
    }

    public func load(account: String) throws -> String? {
        lock.withLock { storage[account] }
    }

    public func save(_ secret: String, account: String) throws {
        lock.withLock { storage[account] = secret }
    }

    public func delete(account: String) throws {
        lock.withLock { _ = storage.removeValue(forKey: account) }
    }

    public var allSecrets: [String: String] {
        lock.withLock { storage }
    }
}

/// Why `AccountStore.save` refused a draft that is valid by itself.
public enum AccountStoreError: Error, Equatable, Sendable {
    /// Another saved profile already has this `user@domain`.
    case duplicateAccount
}

/// Owns saved `AccountProfile` persistence, the register switches, validation, and secret delegation.
@Observable
public final class AccountStore {
    private enum Keys {
        static let profiles = "accountProfiles"
        /// Written by versions that had one selected profile; read once by the register-switch migration.
        static let legacySelectedID = "selectedAccountProfileID"
        static let didMigrateLegacy = "didMigrateLegacyAccount"
        static let didMigrateRegisterSwitch = "didMigrateRegisterSwitch"
        static let legacyUser = "user"
        static let legacyServer = "server"
        static let legacyPort = "port"
        static let legacyTCP = "tcp"
    }

    public private(set) var profiles: [AccountProfile] = []

    /// Profiles whose register switch is on, in list order.
    public var switchedOn: [AccountProfile] { profiles.filter(\.register) }

    public func isSwitchedOn(id: UUID) -> Bool {
        profiles.contains { $0.id == id && $0.register }
    }

    /// Turns a profile's register switch on or off and persists it; an unknown id does nothing.
    public func setRegister(_ on: Bool, id: UUID) {
        guard let index = profiles.firstIndex(where: { $0.id == id }) else { return }
        profiles[index].register = on
        persist()
    }

    /// True when an earlier profile has the same `user@domain`: such a profile (stored by an older build)
    /// is kept, but cannot be switched on, since its account is already the earlier one's.
    public func isDuplicateOfEarlier(id: UUID) -> Bool {
        guard let index = profiles.firstIndex(where: { $0.id == id }) else { return false }
        let profile = profiles[index]
        return profiles[..<index].contains { $0.user == profile.user && $0.domain == profile.domain }
    }

    /// The profiles that register at launch: the ones switched on, else with `autoRegister` the first one,
    /// for this launch only (its stored switch does not change).
    public func profilesToRegisterAtLaunch(autoRegister: Bool) -> [AccountProfile] {
        let on = switchedOn
        if !on.isEmpty || !autoRegister { return on }
        return profiles.first.map { [$0] } ?? []
    }

    /// Nil for an ephemeral store: nothing is loaded, migrated, or persisted.
    @ObservationIgnored private let defaults: UserDefaults?
    @ObservationIgnored private let secrets: any SecretStore

    public init(defaults: UserDefaults?, secrets: any SecretStore) {
        self.defaults = defaults
        self.secrets = secrets
        guard defaults != nil else { return }
        loadPersisted()
        migrateLegacyIfNeeded()
        migrateRegisterSwitchIfNeeded()
    }

    /// Before the switch only the selected profile (the stored one, else the first) registered at launch, and
    /// only with `autoRegister`: keep exactly that one on, once. The stored selection is dropped after it.
    private func migrateRegisterSwitchIfNeeded() {
        guard let defaults else { return }
        guard !defaults.bool(forKey: Keys.didMigrateRegisterSwitch) else { return }
        let selectedID =
            defaults.string(forKey: Keys.legacySelectedID).flatMap(UUID.init(uuidString:))
            .flatMap { id in profiles.contains { $0.id == id } ? id : nil } ?? profiles.first?.id
        profiles = profiles.map { profile in
            var copy = profile
            copy.register = profile.id == selectedID && profile.register
            return copy
        }
        defaults.removeObject(forKey: Keys.legacySelectedID)
        defaults.set(true, forKey: Keys.didMigrateRegisterSwitch)
        persist()
    }

    /// An account store for an ephemeral CLI session: in memory only, no reads or writes of
    /// `UserDefaults` or the real Keychain.
    public static func ephemeral() -> AccountStore {
        AccountStore(defaults: nil, secrets: InMemorySecretStore())
    }

    @discardableResult
    public func save(_ draft: AccountDraft) throws -> AccountProfile {
        let (profile, password) = try draft.validate().get()
        let existing = profiles.first { $0.id == profile.id }
        let movesOntoAnother = existing.map { $0.user != profile.user || $0.domain != profile.domain } ?? true
        if movesOntoAnother,
            profiles.contains(where: { $0.id != profile.id && $0.user == profile.user && $0.domain == profile.domain })
        {
            throw AccountStoreError.duplicateAccount
        }
        // An empty password never overwrites a stored secret: the editor saves before its
        // async password load lands, and a failed Keychain read must not wipe it.
        if !password.isEmpty {
            try secrets.save(password, account: profile.id.uuidString)
        }
        if let index = profiles.firstIndex(where: { $0.id == profile.id }) {
            profiles[index] = profile
        } else {
            profiles.append(profile)
        }
        persist()
        return profile
    }

    public func delete(id: UUID) throws {
        guard let index = profiles.firstIndex(where: { $0.id == id }) else { return }
        try secrets.delete(account: id.uuidString)
        profiles.remove(at: index)
        persist()
    }

    public func password(for id: UUID) throws -> String? {
        try secrets.load(account: id.uuidString)
    }

    public func migrateLegacyIfNeeded() {
        guard let defaults else { return }
        guard !defaults.bool(forKey: Keys.didMigrateLegacy) else { return }
        defer { defaults.set(true, forKey: Keys.didMigrateLegacy) }

        guard profiles.isEmpty else { return }
        let rawUser = defaults.string(forKey: Keys.legacyUser) ?? ""
        let trimmedUser = rawUser.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedServer = (defaults.string(forKey: Keys.legacyServer) ?? "")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedUser.isEmpty, !trimmedServer.isEmpty else { return }

        let port: UInt16
        if let rawPort = defaults.object(forKey: Keys.legacyPort) as? Int,
            rawPort >= 1, rawPort <= Int(UInt16.max)
        {
            port = UInt16(rawPort)
        } else {
            port = 5060
        }
        let transport: Phone.Transport = defaults.bool(forKey: Keys.legacyTCP) ? .tcp : .udp

        let profile = AccountProfile(
            label: "",
            user: trimmedUser,
            domain: trimmedServer,
            port: port,
            transport: transport,
            outboundProxy: nil,
            register: false
        )

        if let legacyPassword = (try? secrets.load(account: rawUser))
            ?? (rawUser != trimmedUser ? (try? secrets.load(account: trimmedUser)) : nil)
        {
            try? secrets.save(legacyPassword, account: profile.id.uuidString)
        }

        profiles = [profile]
        persist()
    }

    private func loadPersisted() {
        guard let defaults else { return }
        if let data = defaults.data(forKey: Keys.profiles),
            let decoded = try? JSONDecoder().decode([AccountProfile].self, from: data)
        {
            profiles = decoded
        }
    }

    private func persist() {
        guard let defaults else { return }
        if let data = try? JSONEncoder().encode(profiles) {
            defaults.set(data, forKey: Keys.profiles)
        }
    }
}
