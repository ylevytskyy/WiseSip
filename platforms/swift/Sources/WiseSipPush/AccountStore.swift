#if os(iOS)
import Foundation
import Security
import WiseSip

/// What a sign-in leaves on the device: the account (with the gateway's `sip_proxy` as its outbound proxy), where the
/// gateway is, the device id and the secret the gateway gave, and the push token it was last told.
struct StoredSignIn: Codable, Equatable, Sendable {
    var account: Phone.Account
    var gateway: URL
    var deviceID: String
    var secret: String
    var token: String
}

/// Where the sign-in is kept (a test gives it a fake).
@MainActor protocol AccountStoring: AnyObject {
    func load() throws -> StoredSignIn?
    func save(_ signIn: StoredSignIn) throws
    func clear() throws
}

struct KeychainError: Error, Equatable { var status: OSStatus }

/// One Keychain item, readable after the first unlock (a push may wake the app while the phone is locked) and never
/// copied to another device.
@MainActor final class KeychainAccountStore: AccountStoring {
    private let service: String
    private let name = "sign-in"

    init(service: String = "org.wisesip.push") { self.service = service }

    private var query: [String: Any] {
        [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service, kSecAttrAccount as String: name]
    }

    func load() throws -> StoredSignIn? {
        var request = query
        request[kSecReturnData as String] = true
        request[kSecMatchLimit as String] = kSecMatchLimitOne
        var found: CFTypeRef?
        let status = SecItemCopyMatching(request as CFDictionary, &found)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess, let data = found as? Data else { throw KeychainError(status: status) }
        return try JSONDecoder().decode(StoredSignIn.self, from: data)
    }

    func save(_ signIn: StoredSignIn) throws {
        try clear()
        var item = query
        item[kSecValueData as String] = try JSONEncoder().encode(signIn)
        item[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        let status = SecItemAdd(item as CFDictionary, nil)
        guard status == errSecSuccess else { throw KeychainError(status: status) }
    }

    func clear() throws {
        let status = SecItemDelete(query as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else { throw KeychainError(status: status) }
    }
}
#endif
