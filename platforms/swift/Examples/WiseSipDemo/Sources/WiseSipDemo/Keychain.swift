import Foundation
import Security
import WiseSipDemoKit

/// The account password, as a generic password of service "WiseSipDemo".
enum Keychain {
    struct Failure: Error, CustomStringConvertible {
        let status: OSStatus
        var description: String { "keychain status \(status)" }
    }

    private static let service = "WiseSipDemo"

    private static func query(_ account: String) -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
    }

    static func load(account: String) throws -> String? {
        var q = query(account)
        q[kSecReturnData as String] = true
        q[kSecMatchLimit as String] = kSecMatchLimitOne
        var out: CFTypeRef?
        let status = SecItemCopyMatching(q as CFDictionary, &out)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess, let data = out as? Data else { throw Failure(status: status) }
        return String(data: data, encoding: .utf8)
    }

    static func save(_ password: String, account: String) throws {
        let data = Data(password.utf8)
        let status = SecItemUpdate(query(account) as CFDictionary, [kSecValueData as String: data] as CFDictionary)
        if status == errSecSuccess { return }
        guard status == errSecItemNotFound else { throw Failure(status: status) }
        var add = query(account)
        add[kSecValueData as String] = data
        let added = SecItemAdd(add as CFDictionary, nil)
        guard added == errSecSuccess else { throw Failure(status: added) }
    }

    static func delete(account: String) throws {
        let status = SecItemDelete(query(account) as CFDictionary)
        if status == errSecSuccess || status == errSecItemNotFound { return }
        throw Failure(status: status)
    }
}

/// `SecretStore` backed by the macOS Keychain for `AccountStore`.
struct KeychainSecretStore: SecretStore {
    func load(account: String) throws -> String? {
        try Keychain.load(account: account)
    }

    func save(_ secret: String, account: String) throws {
        try Keychain.save(secret, account: account)
    }

    func delete(account: String) throws {
        try Keychain.delete(account: account)
    }
}
