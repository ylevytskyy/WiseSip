import Foundation
import Security

public enum SecretsError: Error, Equatable {
    case keychain(OSStatus)
    case randomFailed(Int32)
    case malformed
}

/// The end-to-end key of an account and whether this call made it (the Keychain had none).
public struct EndToEndKey: Equatable, Sendable {
    public let data: Data
    public let isNew: Bool
    public init(data: Data, isNew: Bool) { self.data = data; self.isNew = isNew }
}

public protocol SecretStore: Sendable {
    func password(for user: String) -> String?
    func setPassword(_: String, for user: String) throws
    /// 32 random bytes, made once per user and returned unchanged afterwards; `isNew` is true only for the call that made them.
    func endToEndKey(for user: String) throws -> EndToEndKey
    /// Deletes only the end-to-end key (also when there is none).
    func removeEndToEndKey(for user: String) throws
    func removeAll(for user: String) throws
}

private let keyLength = 32

private func randomKey() throws -> Data {
    var bytes = [UInt8](repeating: 0, count: keyLength)
    let status = SecRandomCopyBytes(kSecRandomDefault, keyLength, &bytes)
    guard status == errSecSuccess else { throw SecretsError.randomFailed(status) }
    return Data(bytes)
}

/// The attribute dictionaries of the Keychain calls, apart from the calls so tests can read them.
enum KeychainAttributes {
    /// Finds one item. iOS uses the data-protection keychain; macOS the legacy login keychain, like the demo (the
    /// data-protection keychain needs a keychain-access-groups entitlement and a team, which the ad-hoc signed app
    /// does not have: -34018).
    static func query(service: String, account: String) -> [String: Any] {
        var q: [String: Any] = [kSecClass as String: kSecClassGenericPassword,
                                kSecAttrService as String: service,
                                kSecAttrAccount as String: account]
        #if os(iOS)
        q[kSecUseDataProtectionKeychain as String] = true
        #endif
        return q
    }

    /// A new item: the query plus the value and the accessibility.
    static func add(service: String, account: String, data: Data) -> [String: Any] {
        var q = query(service: service, account: account)
        q[kSecValueData as String] = data
        q[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        return q
    }

    /// What changes in an existing item: the value, and the accessibility of an item an older build made.
    static func update(data: Data) -> [String: Any] {
        [kSecValueData as String: data,
         kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly]
    }
}

/// The app's secrets in the Keychain (`kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly`). Holds only the service name.
public struct KeychainSecrets: SecretStore {
    private let service: String

    public init(service: String) { self.service = service }

    private func query(_ account: String) -> [String: Any] {
        KeychainAttributes.query(service: service, account: account)
    }

    private func read(_ account: String) throws -> Data? {
        var q = query(account)
        q[kSecReturnData as String] = true
        q[kSecMatchLimit as String] = kSecMatchLimitOne
        var item: CFTypeRef?
        let status = SecItemCopyMatching(q as CFDictionary, &item)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess else { throw SecretsError.keychain(status) }
        guard let data = item as? Data else { throw SecretsError.malformed }
        return data
    }

    private func add(_ account: String, _ data: Data) -> OSStatus {
        SecItemAdd(KeychainAttributes.add(service: service, account: account, data: data) as CFDictionary, nil)
    }

    private func write(_ account: String, _ data: Data) throws {
        var status = add(account, data)
        if status == errSecDuplicateItem {
            status = SecItemUpdate(query(account) as CFDictionary, KeychainAttributes.update(data: data) as CFDictionary)
        }
        guard status == errSecSuccess else { throw SecretsError.keychain(status) }
    }

    private func delete(_ account: String) throws {
        let status = SecItemDelete(query(account) as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else { throw SecretsError.keychain(status) }
    }

    public func password(for user: String) -> String? {
        guard let data = try? read("password:\(user)") else { return nil }
        return String(data: data, encoding: .utf8)
    }

    public func setPassword(_ password: String, for user: String) throws {
        try write("password:\(user)", Data(password.utf8))
    }

    public func endToEndKey(for user: String) throws -> EndToEndKey {
        let account = "e2e-key:\(user)"
        if let existing = try read(account) { return EndToEndKey(data: existing, isNew: false) }
        let key = try randomKey()
        let status = add(account, key)
        if status == errSecDuplicateItem, let winner = try read(account) { return EndToEndKey(data: winner, isNew: false) }  // lost a race
        guard status == errSecSuccess else { throw SecretsError.keychain(status) }
        return EndToEndKey(data: key, isNew: true)
    }

    public func removeEndToEndKey(for user: String) throws {
        try delete("e2e-key:\(user)")
    }

    public func removeAll(for user: String) throws {
        try delete("password:\(user)")
        try removeEndToEndKey(for: user)
    }
}

/// In-memory secrets for tests and previews.
public final class MemorySecrets: SecretStore, @unchecked Sendable {
    private let lock = NSLock()
    private var passwords: [String: String] = [:]
    private var keys: [String: Data] = [:]

    public init() {}

    public func password(for user: String) -> String? {
        lock.withLock { passwords[user] }
    }

    public func setPassword(_ password: String, for user: String) throws {
        lock.withLock { passwords[user] = password }
    }

    public func endToEndKey(for user: String) throws -> EndToEndKey {
        try lock.withLock {
            if let existing = keys[user] { return EndToEndKey(data: existing, isNew: false) }
            let key = try randomKey()
            keys[user] = key
            return EndToEndKey(data: key, isNew: true)
        }
    }

    public func removeEndToEndKey(for user: String) throws {
        lock.withLock { keys[user] = nil }
    }

    public func removeAll(for user: String) throws {
        lock.withLock {
            passwords[user] = nil
            keys[user] = nil
        }
    }
}
