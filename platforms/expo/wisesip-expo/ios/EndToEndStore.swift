import Foundation
import Security

/// The end-to-end key and state of the module's accounts, per app-chosen namespace: the key in the Keychain (service
/// `<namespace>`, account `e2e-key:<user>`), the state in `<Application Support>/<namespace>/<hex user>.state`, and a
/// `<hex user>.stale` marker beside it while a state that lags the Core could not be deleted. Foundation and Security only
/// (no Expo, no SDK), so scripts/test-expo-e2e-store.sh compiles it alone on macOS. Nothing here logs a key or a state.
final class EndToEndStore: @unchecked Sendable {
    /// What a start of an account gets: its key, the state to load (nil: a new identity) and whether the user must be told
    /// that a lost key made it a new identity (a state file was there, its key was not).
    struct Start: Equatable, Sendable {
        let key: Data
        let state: Data?
        let newIdentity: Bool
    }

    let directory: URL
    private let keys: KeyStore
    private let file: StateFile
    private let lock = NSLock()
    /// Users whose failed save left a file that could not be deleted, for when the marker could not be written either.
    private var stale: Set<String> = []

    init(directory: URL, keys: KeyStore) {
        self.directory = directory
        self.keys = keys
        self.file = StateFile(directory: directory)
    }

    /// The store of `namespace`: a directory of `base` (default: Application Support) and the Keychain service `namespace`.
    convenience init(namespace: String, base: URL? = nil, keys: KeyStore? = nil) {
        let base = base ?? URL.applicationSupportDirectory
        self.init(directory: base.appendingPathComponent(Self.directoryName(of: namespace), isDirectory: true),
                  keys: keys ?? KeychainKeys(service: namespace))
    }

    /// A namespace of letters, digits, `.`, `-` and `_` is its own name; any other (a path, `..`, empty) is `~` and its hex,
    /// which no plain name can be.
    static func directoryName(of namespace: String) -> String {
        let plain = !namespace.isEmpty && namespace != "." && namespace != ".."
            && namespace.unicodeScalars.allSatisfy { $0.isASCII && (CharacterSet.alphanumerics.contains($0) || "._-".unicodeScalars.contains($0)) }
        return plain ? namespace : "~" + StateFile.name(of: namespace)
    }

    private func marker(_ user: String) -> URL {
        directory.appendingPathComponent(StateFile.name(of: user) + ".stale", isDirectory: false)
    }

    /// Before an account starts: a stale state is deleted first (`staleLocked` while it cannot be); the file is read before
    /// the key is made (`stateUnreadable`, the file kept, no key made: a key stored now would count as the old file's key at
    /// the next start); a key made now cannot open an old file, so the file is deleted and the start is a new identity
    /// (`staleLocked` while it cannot be deleted, the new key removed again).
    func start(user: String) throws -> Start {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let marker = marker(user)
        let isStale = lock.withLock { stale.contains(user) } || FileManager.default.fileExists(atPath: marker.path)
        if isStale {
            guard file.remove(user: user) else { throw Failure.staleLocked }
            // A marker left behind would delete a good state at every later start.
            if FileManager.default.fileExists(atPath: marker.path) {
                guard (try? FileManager.default.removeItem(at: marker)) != nil else { throw Failure.staleLocked }
            }
            lock.withLock { _ = stale.remove(user) }
        }
        let saved: Data?
        do { saved = try file.load(user: user) } catch { throw Failure.stateUnreadable }
        let key = try keys.key(for: user)
        if key.isNew, saved != nil {
            // The file left beside the new key would be loaded with it at every later start (and refused by the Core): while it
            // cannot be deleted, the key goes too, so the next start meets the same case again; if even that fails, it is stale.
            guard file.remove(user: user) else {
                if (try? keys.removeKey(for: user)) == nil {
                    lock.withLock { _ = stale.insert(user) }
                    try? Data().write(to: marker, options: .atomic)
                }
                throw Failure.staleLocked
            }
            return Start(key: key.data, state: nil, newIdentity: true)
        }
        return Start(key: key.data, state: key.isNew ? nil : saved, newIdentity: false)
    }

    /// The SDK's `save`: on a Core thread, before the Core goes on. False: nothing was written (see `saveFailed`).
    func save(_ blob: Data, user: String) -> Bool { file.save(blob, user: user) }

    /// After a failed save, once the account is stopped: the file lags the Core, so it is deleted; when that fails, a
    /// marker (and, if even that fails, this store's memory) keeps the next start from loading it. True: the file is gone.
    @discardableResult
    func saveFailed(user: String) -> Bool {
        if file.remove(user: user) { return true }
        lock.withLock { _ = stale.insert(user) }
        try? Data().write(to: marker(user), options: .atomic)
        return false
    }

    /// Deletes the user's key, state and marker (the account was removed).
    func forget(user: String) throws {
        try keys.removeKey(for: user)
        file.remove(user: user)
        try? FileManager.default.removeItem(at: marker(user))
        lock.withLock { _ = stale.remove(user) }
    }

    /// Why the store refused. `stateUnreadable`: a state file is there and cannot be read (it is kept). `staleLocked`: a state
    /// that must go cannot be deleted yet (a save failed earlier, or its key was lost). The rest: the Keychain or the random source.
    enum Failure: Error, Equatable {
        case stateUnreadable
        case staleLocked
        case keychain(OSStatus)
        case randomFailed(Int32)
        case malformed
    }

    /// The key of a user and whether this call made it (there was none).
    struct Key: Equatable, Sendable {
        let data: Data
        let isNew: Bool
    }

    /// Where the 32-byte keys live: the Keychain in the app, memory in tests.
    protocol KeyStore: Sendable {
        /// Made once per user and returned unchanged afterwards; `isNew` is true only for the call that made it.
        func key(for user: String) throws -> Key
        /// No key is left for the user (also when there was none).
        func removeKey(for user: String) throws
    }

    static let keyLength = 32

    static func randomKey() throws -> Data {
        var bytes = [UInt8](repeating: 0, count: keyLength)
        let status = SecRandomCopyBytes(kSecRandomDefault, keyLength, &bytes)
        guard status == errSecSuccess else { throw Failure.randomFailed(status) }
        return Data(bytes)
    }

    /// The attribute dictionaries of the Keychain calls, apart from the calls so tests can read them.
    enum KeychainAttributes {
        /// One item. iOS uses the data-protection keychain; macOS (the tests) the legacy login keychain, which needs no
        /// keychain-access-groups entitlement.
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

    /// The keys in the Keychain: service `service`, account `e2e-key:<user>`, `AfterFirstUnlockThisDeviceOnly`.
    struct KeychainKeys: KeyStore {
        let service: String

        private func query(_ user: String) -> [String: Any] {
            KeychainAttributes.query(service: service, account: "e2e-key:\(user)")
        }

        private func read(_ user: String) throws -> Data? {
            var q = query(user)
            q[kSecReturnData as String] = true
            q[kSecMatchLimit as String] = kSecMatchLimitOne
            var item: CFTypeRef?
            let status = SecItemCopyMatching(q as CFDictionary, &item)
            if status == errSecItemNotFound { return nil }
            guard status == errSecSuccess else { throw Failure.keychain(status) }
            guard let data = item as? Data else { throw Failure.malformed }
            return data
        }

        func key(for user: String) throws -> Key {
            if let existing = try read(user) { return Key(data: existing, isNew: false) }
            let key = try EndToEndStore.randomKey()
            let attributes = KeychainAttributes.add(service: service, account: "e2e-key:\(user)", data: key)
            let status = SecItemAdd(attributes as CFDictionary, nil)
            if status == errSecDuplicateItem, let winner = try read(user) { return Key(data: winner, isNew: false) }  // lost a race
            guard status == errSecSuccess else { throw Failure.keychain(status) }
            return Key(data: key, isNew: true)
        }

        func removeKey(for user: String) throws {
            let status = SecItemDelete(query(user) as CFDictionary)
            guard status == errSecSuccess || status == errSecItemNotFound else { throw Failure.keychain(status) }
        }
    }

    /// Keys in memory, for tests.
    final class MemoryKeys: KeyStore, @unchecked Sendable {
        private let lock = NSLock()
        private var keys: [String: Data] = [:]

        init() {}

        func key(for user: String) throws -> Key {
            try lock.withLock {
                if let existing = keys[user] { return Key(data: existing, isNew: false) }
                let key = try EndToEndStore.randomKey()
                keys[user] = key
                return Key(data: key, isNew: true)
            }
        }

        func removeKey(for user: String) throws {
            lock.withLock { keys[user] = nil }
        }
    }
    /// The E2E state blob of each account, one file per user in `directory`. The SDK saves from a Core thread, so a save
    /// never touches the main actor; the write is atomic and any thread may call it.
    struct StateFile: Sendable {
        let directory: URL

        init(directory: URL) { self.directory = directory }

        /// The user as lowercase hex of its UTF-8 bytes: no separator, dot or NUL can reach the file system.
        static func name(of user: String) -> String { user.utf8.map { String(format: "%02x", $0) }.joined() }

        private func url(for user: String) -> URL {
            directory.appendingPathComponent(Self.name(of: user) + ".state", isDirectory: false)
        }

        /// nil when the user has no file; throws when a file is there and cannot be read, so the caller never takes an
        /// unreadable state for a missing one.
        func load(user: String) throws -> Data? {
            do {
                return try Data(contentsOf: url(for: user))
            } catch let error as CocoaError where error.code == .fileReadNoSuchFile {
                return nil
            }
        }

        /// Atomic everywhere; on iOS also encrypted until the first unlock after boot.
        static var writeOptions: Data.WritingOptions {
            #if os(iOS)
            [.atomic, .completeFileProtectionUntilFirstUserAuthentication]
            #else
            [.atomic]
            #endif
        }

        /// Atomic; false means nothing was written.
        func save(_ blob: Data, user: String) -> Bool {
            do {
                try blob.write(to: url(for: user), options: Self.writeOptions)
                return true
            } catch {
                return false
            }
        }

        /// True when no file is left for the user (also when there was none); false when the delete failed.
        @discardableResult
        func remove(user: String) -> Bool {
            let url = url(for: user)
            do {
                try FileManager.default.removeItem(at: url)
                return true
            } catch {
                return !FileManager.default.fileExists(atPath: url.path)
            }
        }
    }
}
