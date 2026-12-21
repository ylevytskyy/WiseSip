import Foundation
import Security
import Testing
@testable import MessengerKit

@Suite struct SecretsTests {
    private func exercise(_ secrets: SecretStore, user: String) throws {
        try secrets.setPassword("pw-1", for: user)
        #expect(secrets.password(for: user) == "pw-1")
        let first = try secrets.endToEndKey(for: user)
        #expect(first.data.count == 32)
        #expect(first.isNew)
        let again = try secrets.endToEndKey(for: user)
        #expect(again.data == first.data)
        #expect(!again.isNew)
        try secrets.removeAll(for: user)
        #expect(secrets.password(for: user) == nil)
        let second = try secrets.endToEndKey(for: user)
        #expect(second.data.count == 32)
        #expect(second.isNew)
        #expect(second.data != first.data)
        try secrets.removeAll(for: user)
    }

    @Test func memorySecretsKeepOneKeyAndForgetOnRemove() throws {
        try exercise(MemorySecrets(), user: "1211")
    }

    @Test func memorySecretsKeepUsersApart() throws {
        let secrets = MemorySecrets()
        try secrets.setPassword("a", for: "1")
        #expect(secrets.password(for: "2") == nil)
        #expect(try secrets.endToEndKey(for: "1").data != secrets.endToEndKey(for: "2").data)
    }

    @Test func anAddedItemIsReadableAfterFirstUnlockOnThisDeviceOnly() {
        let attributes = KeychainAttributes.add(service: "s", account: "a", data: Data([1]))
        #expect(attributes[kSecAttrAccessible as String] as? String == kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly as String)
        #expect(attributes[kSecValueData as String] as? Data == Data([1]))
        #expect(attributes[kSecAttrService as String] as? String == "s")
        #expect(attributes[kSecAttrAccount as String] as? String == "a")
    }

    @Test func anUpdateAlsoSetsTheAccessibilityOfAnOlderItem() {
        let attributes = KeychainAttributes.update(data: Data([2]))
        #expect(attributes[kSecAttrAccessible as String] as? String == kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly as String)
        #expect(attributes[kSecValueData as String] as? Data == Data([2]))
    }

    @Test func onlyIOSUsesTheDataProtectionKeychain() {
        let query = KeychainAttributes.query(service: "s", account: "a")
        #if os(iOS)
        #expect(query[kSecUseDataProtectionKeychain as String] as? Bool == true)
        #else
        #expect(query[kSecUseDataProtectionKeychain as String] == nil)
        #endif
        #expect(query[kSecClass as String] as? String == kSecClassGenericPassword as String)
    }

    @Test func keychainSecretsBehaveLikeMemorySecrets() throws {
        let service = "com.wisesip.messenger.tests.\(UUID().uuidString)"
        let secrets = KeychainSecrets(service: service)
        let user = "1211"
        defer { try? secrets.removeAll(for: user) }
        do {
            try secrets.setPassword("pw-1", for: user)
        } catch let error as SecretsError {
            // Skip only when the keychain is genuinely unreachable (locked, no user interaction possible); the
            // app's restart stage (4.11) proves the Keychain then. A missing entitlement (-34018) is a failure.
            if case .keychain(let status) = error, status == errSecInteractionNotAllowed {
                Issue.record("SKIPPED: keychain not reachable from the unit-test bundle (OSStatus \(status)); the restart stage proves it", severity: .warning)
                return
            }
            throw error
        }
        try exercise(secrets, user: user)
    }
}
