// Tests of ios/EndToEndStore.swift, compiled with it by scripts/test-expo-e2e-store.sh (plain swiftc, no XCTest, no Expo).
// Ports of the Swift Messenger's StateFileTests (8) and the Keychain cases of SecretsTests (4), then the store's own cases
// (the storage half of the AccountService state-file cases). Nothing here prints a key, a state blob or a text.
import Foundation
import Security

// MARK: - Harness

nonisolated(unsafe) private var failures: [String] = []
nonisolated(unsafe) private var current = ""

private func expect(_ condition: Bool, _ what: String = "", file: StaticString = #file, line: UInt = #line) {
    if !condition { failures.append("\(current): line \(line) \(what)") }
}

private func expectThrows(_ what: String = "", line: UInt = #line, _ body: () throws -> Void) {
    do {
        try body()
        failures.append("\(current): line \(line) expected a throw \(what)")
    } catch {}
}

private func tempDirectory() -> URL {
    let url = FileManager.default.temporaryDirectory.appendingPathComponent("e2e-store-\(UUID().uuidString)")
    try! FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
    return url
}

private func cleanUp(_ url: URL) {
    // Undo what a test made read-only or immutable, then delete.
    if let items = FileManager.default.enumerator(atPath: url.path) {
        for case let item as String in items {
            try? FileManager.default.setAttributes([.immutable: false, .posixPermissions: 0o700],
                                                   ofItemAtPath: url.appendingPathComponent(item).path)
        }
    }
    try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: url.path)
    try? FileManager.default.removeItem(at: url)
}

private func hex(_ user: String) -> String { user.utf8.map { String(format: "%02x", $0) }.joined() }

// MARK: - StateFile (port of StateFileTests, 8)

private func saveLoadRemoveRoundTrip() throws {
    let directory = tempDirectory()
    defer { cleanUp(directory) }
    let file = EndToEndStore.StateFile(directory: directory)
    expect(try file.load(user: "1211") == nil)
    expect(file.save(Data([1, 2, 3]), user: "1211"))
    expect(try file.load(user: "1211") == Data([1, 2, 3]))
    expect(try file.load(user: "1212") == nil)
    file.remove(user: "1211")
    expect(try file.load(user: "1211") == nil)
}

private func aFileThatCannotBeReadIsNotTakenForAMissingOne() throws {
    let directory = tempDirectory()
    defer { cleanUp(directory) }
    let file = EndToEndStore.StateFile(directory: directory)
    expect(try file.load(user: "1211") == nil)
    expect(file.save(Data([1, 2, 3]), user: "1211"))
    let path = directory.appendingPathComponent(hex("1211") + ".state").path
    try FileManager.default.setAttributes([.posixPermissions: 0o000], ofItemAtPath: path)
    expectThrows("for an unreadable file") { _ = try file.load(user: "1211") }
}

private func theWriteIsAtomicAndOniOSProtectedUntilFirstUnlock() throws {
    let options = EndToEndStore.StateFile.writeOptions
    expect(options.contains(.atomic))
    #if os(iOS)
    expect(options.contains(.completeFileProtectionUntilFirstUserAuthentication))
    #endif
}

private func hundredConcurrentSavesLeaveOneWholeBlob() throws {
    let directory = tempDirectory()
    defer { cleanUp(directory) }
    let file = EndToEndStore.StateFile(directory: directory)
    let blobs = (0..<100).map { index in Data(repeating: UInt8(index), count: 64 * 1024) }
    let lock = NSLock()
    nonisolated(unsafe) var allSaved = true
    DispatchQueue.concurrentPerform(iterations: blobs.count) { index in
        let saved = file.save(blobs[index], user: "1211")
        lock.withLock { allSaved = allSaved && saved }
    }
    expect(allSaved, "every save")
    let loaded = try file.load(user: "1211")
    expect(loaded.map { blobs.contains($0) } ?? false, "one whole blob")
}

private func saveToReadOnlyDirectoryReturnsFalse() throws {
    let directory = tempDirectory()
    defer { cleanUp(directory) }
    try FileManager.default.setAttributes([.posixPermissions: 0o500], ofItemAtPath: directory.path)
    expect(EndToEndStore.StateFile(directory: directory).save(Data([9]), user: "1211") == false)
}

private func removeSaysWhetherTheFileIsGone() throws {
    let directory = tempDirectory()
    defer { cleanUp(directory) }
    let file = EndToEndStore.StateFile(directory: directory)
    expect(file.remove(user: "1211"), "nothing there: gone")
    expect(file.save(Data([1]), user: "1211"))
    expect(file.remove(user: "1211"))
    expect(try file.load(user: "1211") == nil)
    expect(file.save(Data([2]), user: "1211"))
    try FileManager.default.setAttributes([.posixPermissions: 0o500], ofItemAtPath: directory.path)
    expect(file.remove(user: "1211") == false)
    expect(try file.load(user: "1211") == Data([2]))
}

private func userNameCannotEscapeTheDirectory() throws {
    let parent = tempDirectory()
    defer { cleanUp(parent) }
    let directory = parent.appendingPathComponent("state")
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    let file = EndToEndStore.StateFile(directory: directory)
    for user in ["../x", "a/b", "..", "/etc/passwd", "x\u{0}y"] {
        expect(file.save(Data([7]), user: user), "user \(user.debugDescription)")
        expect(try file.load(user: user) == Data([7]))
    }
    expect(try FileManager.default.contentsOfDirectory(atPath: parent.path) == ["state"])
    let inside = try FileManager.default.contentsOfDirectory(atPath: directory.path)
    expect(inside.count == 5)
    expect(inside.allSatisfy { !$0.contains("/") && $0 != ".." && $0 != "." })
}

private func differentUsersGetDifferentFiles() throws {
    let directory = tempDirectory()
    defer { cleanUp(directory) }
    let file = EndToEndStore.StateFile(directory: directory)
    expect(file.save(Data([1]), user: "a"))
    expect(file.save(Data([2]), user: "b"))
    expect(try file.load(user: "a") == Data([1]))
    expect(try file.load(user: "b") == Data([2]))
}

// MARK: - Keychain (port of the Keychain cases of SecretsTests, 4; passwords stay in expo-secure-store, so only the key)

/// A key store keeps one 32-byte key per user, says which call made it, and makes a different one after a remove.
private func exercise(_ keys: EndToEndStore.KeyStore, user: String) throws {
    let first = try keys.key(for: user)
    expect(first.data.count == 32)
    expect(first.isNew)
    let again = try keys.key(for: user)
    expect(again.data == first.data)
    expect(!again.isNew)
    try keys.removeKey(for: user)
    let second = try keys.key(for: user)
    expect(second.data.count == 32)
    expect(second.isNew)
    expect(second.data != first.data)
    try keys.removeKey(for: user)
}

private func anAddedItemIsReadableAfterFirstUnlockOnThisDeviceOnly() throws {
    let attributes = EndToEndStore.KeychainAttributes.add(service: "s", account: "a", data: Data([1]))
    expect(attributes[kSecAttrAccessible as String] as? String == kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly as String)
    expect(attributes[kSecValueData as String] as? Data == Data([1]))
    expect(attributes[kSecAttrService as String] as? String == "s")
    expect(attributes[kSecAttrAccount as String] as? String == "a")
}

private func anUpdateAlsoSetsTheAccessibilityOfAnOlderItem() throws {
    let attributes = EndToEndStore.KeychainAttributes.update(data: Data([2]))
    expect(attributes[kSecAttrAccessible as String] as? String == kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly as String)
    expect(attributes[kSecValueData as String] as? Data == Data([2]))
}

private func onlyIOSUsesTheDataProtectionKeychain() throws {
    let query = EndToEndStore.KeychainAttributes.query(service: "s", account: "a")
    #if os(iOS)
    expect(query[kSecUseDataProtectionKeychain as String] as? Bool == true)
    #else
    expect(query[kSecUseDataProtectionKeychain as String] == nil)
    #endif
    expect(query[kSecClass as String] as? String == kSecClassGenericPassword as String)
}

/// The one real Keychain case: the item is named `e2e-key:<user>` under the service.
private func theKeychainKeepsOneKeyAndForgetsItOnRemove() throws {
    let service = "org.wisesip.expo.tests.\(UUID().uuidString)"
    let keys = EndToEndStore.KeychainKeys(service: service)
    let user = "1221"
    defer { try? keys.removeKey(for: user) }
    do {
        _ = try keys.key(for: user)
        try keys.removeKey(for: user)
    } catch EndToEndStore.Failure.keychain(let status) where status == errSecInteractionNotAllowed {
        print("  SKIPPED: the keychain is not reachable (OSStatus \(status))")
        return
    }
    try exercise(keys, user: user)
    let made = try keys.key(for: user)
    var query = EndToEndStore.KeychainAttributes.query(service: service, account: "e2e-key:\(user)")
    query[kSecReturnData as String] = true
    var item: CFTypeRef?
    expect(SecItemCopyMatching(query as CFDictionary, &item) == errSecSuccess, "the item is e2e-key:<user>")
    expect(item as? Data == made.data)
}

private func aMemoryKeyStoreBehavesLikeTheKeychain() throws {
    try exercise(EndToEndStore.MemoryKeys(), user: "1221")
}

// MARK: - EndToEndStore (the storage half of the AccountService state-file cases)

private func stateURL(_ directory: URL, _ user: String) -> URL { directory.appendingPathComponent(hex(user) + ".state") }
private func markerURL(_ directory: URL, _ user: String) -> URL { directory.appendingPathComponent(hex(user) + ".stale") }
private func exists(_ url: URL) -> Bool { FileManager.default.fileExists(atPath: url.path) }

/// A store over a fresh directory and memory keys.
private func makeStore(_ keys: EndToEndStore.KeyStore = EndToEndStore.MemoryKeys()) -> (EndToEndStore, URL) {
    let directory = tempDirectory()
    return (EndToEndStore(directory: directory, keys: keys), directory)
}

private func theFirstStartMakesAKeyAndHasNoStateAndNoNotice() throws {
    let (store, directory) = makeStore()
    defer { cleanUp(directory) }
    let start = try store.start(user: "1221")
    expect(start.key.count == 32)
    expect(start.state == nil)
    expect(!start.newIdentity)
}

private func aRestartLoadsTheSavedStateWithTheSameKey() throws {
    let keys = EndToEndStore.MemoryKeys()
    let (store, directory) = makeStore(keys)
    defer { cleanUp(directory) }
    let first = try store.start(user: "1221")
    expect(store.save(Data([4, 5, 6]), user: "1221"))
    let again = try EndToEndStore(directory: directory, keys: keys).start(user: "1221")
    expect(again.key == first.key)
    expect(again.state == Data([4, 5, 6]))
    expect(!again.newIdentity)
}

private func aNewKeyWithAStateFileDeletesTheFileAndIsANewIdentity() throws {
    let (store, directory) = makeStore()
    defer { cleanUp(directory) }
    expect(store.save(Data([1]), user: "1221"))  // a file whose key is gone (the Keychain was wiped)
    let start = try store.start(user: "1221")
    expect(start.state == nil)
    expect(start.newIdentity)
    expect(!exists(stateURL(directory, "1221")))
}

private func anUnreadableStateFileIsRefusedKeptAndMakesNoKey() throws {
    let keys = EndToEndStore.MemoryKeys()
    let (store, directory) = makeStore(keys)
    defer { cleanUp(directory) }
    expect(store.save(Data([1, 2]), user: "1221"))
    try FileManager.default.setAttributes([.posixPermissions: 0o000], ofItemAtPath: stateURL(directory, "1221").path)
    do {
        _ = try store.start(user: "1221")
        expect(false, "start must throw")
    } catch EndToEndStore.Failure.stateUnreadable {
    } catch {
        expect(false, "wrong error \(error)")
    }
    expect(exists(stateURL(directory, "1221")), "the file is kept")
    expect(try keys.key(for: "1221").isNew, "no key was made")
}

private func aFailedSaveDeletesTheFileAndTheNextStartIsClean() throws {
    let keys = EndToEndStore.MemoryKeys()
    let (store, directory) = makeStore(keys)
    defer { cleanUp(directory) }
    let first = try store.start(user: "1221")
    expect(store.save(Data([1]), user: "1221"))
    expect(store.saveFailed(user: "1221"), "deleted")
    expect(!exists(stateURL(directory, "1221")))
    expect(!exists(markerURL(directory, "1221")), "no marker when the delete worked")
    let again = try EndToEndStore(directory: directory, keys: keys).start(user: "1221")
    expect(again.key == first.key)
    expect(again.state == nil)
}

private func aStaleMarkerOutlivesTheStoreAndBlocksUntilTheFileCanBeDeleted() throws {
    let keys = EndToEndStore.MemoryKeys()
    let (store, directory) = makeStore(keys)
    defer { cleanUp(directory) }
    _ = try store.start(user: "1221")
    expect(store.save(Data([1]), user: "1221"))
    let file = stateURL(directory, "1221")
    try FileManager.default.setAttributes([.immutable: true], ofItemAtPath: file.path)  // the delete fails
    expect(store.saveFailed(user: "1221") == false, "the delete failed")
    expect(exists(markerURL(directory, "1221")), "the marker is persisted")
    let restarted = EndToEndStore(directory: directory, keys: keys)  // as after an app restart
    do {
        _ = try restarted.start(user: "1221")
        expect(false, "start must throw while the file cannot be deleted")
    } catch EndToEndStore.Failure.staleLocked {
    } catch {
        expect(false, "wrong error \(error)")
    }
    expect(exists(file), "kept while locked")
    try FileManager.default.setAttributes([.immutable: false], ofItemAtPath: file.path)
    let start = try restarted.start(user: "1221")
    expect(start.state == nil, "the lagging state is never loaded")
    expect(!exists(file))
    expect(!exists(markerURL(directory, "1221")), "the marker goes with the file")
}

private func aStaleUserStaysBlockedInThisRunWhenNoMarkerCanBeWritten() throws {
    let (store, directory) = makeStore()
    defer { cleanUp(directory) }
    _ = try store.start(user: "1221")
    expect(store.save(Data([1]), user: "1221"))
    try FileManager.default.setAttributes([.posixPermissions: 0o500], ofItemAtPath: directory.path)
    expect(store.saveFailed(user: "1221") == false)
    do {
        _ = try store.start(user: "1221")
        expect(false, "start must throw")
    } catch EndToEndStore.Failure.staleLocked {
    } catch {
        expect(false, "wrong error \(error)")
    }
    try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: directory.path)
    expect(try store.start(user: "1221").state == nil)
}

/// A key store whose remove fails, to reach the store's last resort.
private final class KeysThatCannotBeRemoved: EndToEndStore.KeyStore, @unchecked Sendable {
    struct Boom: Error {}
    let inner = EndToEndStore.MemoryKeys()
    func key(for user: String) throws -> EndToEndStore.Key { try inner.key(for: user) }
    func removeKey(for user: String) throws { throw Boom() }
}

private func expectStaleLocked(_ store: EndToEndStore, _ what: String, line: UInt = #line) {
    do {
        let start = try store.start(user: "1221")
        expect(false, "\(what): start must throw, got state \(start.state == nil ? "nil" : "of the old file")", line: line)
    } catch EndToEndStore.Failure.staleLocked {
    } catch {
        expect(false, "\(what): wrong error \(error)", line: line)
    }
}

private func aLostKeysStateThatCannotBeDeletedRefusesTheStartAndKeepsNoKeySoALaterStartTriesAgain() throws {
    let keys = EndToEndStore.MemoryKeys()
    let (store, directory) = makeStore(keys)
    defer { cleanUp(directory) }
    expect(store.save(Data([1]), user: "1221"))  // a file whose key is gone (the Keychain was wiped)
    let file = stateURL(directory, "1221")
    try FileManager.default.setAttributes([.immutable: true], ofItemAtPath: file.path)  // the delete fails
    expectStaleLocked(store, "the first start")
    // As after an app restart, the file still locked: refused again, never the old state under the key made before.
    let restarted = EndToEndStore(directory: directory, keys: keys)
    expectStaleLocked(restarted, "a restart")
    expect(exists(file), "kept while locked")
    try FileManager.default.setAttributes([.immutable: false], ofItemAtPath: file.path)
    let start = try restarted.start(user: "1221")
    expect(start.state == nil)
    expect(start.newIdentity, "still a new identity once the file is gone")
    expect(!exists(file))
}

private func whenTheNewKeyCannotBeRemovedEitherTheOldStateIsMarkedStaleAndNeverLoaded() throws {
    let keys = KeysThatCannotBeRemoved()
    let (store, directory) = makeStore(keys)
    defer { cleanUp(directory) }
    expect(store.save(Data([1]), user: "1221"))
    let file = stateURL(directory, "1221")
    try FileManager.default.setAttributes([.immutable: true], ofItemAtPath: file.path)
    expectStaleLocked(store, "the first start")
    expect(exists(markerURL(directory, "1221")), "the marker is persisted")
    let restarted = EndToEndStore(directory: directory, keys: keys)
    expectStaleLocked(restarted, "a restart")
    try FileManager.default.setAttributes([.immutable: false], ofItemAtPath: file.path)
    expect(try restarted.start(user: "1221").state == nil, "the old state is never loaded")
    expect(!exists(file))
}

private func forgetRemovesTheKeyTheStateAndTheMarker() throws {
    let keys = EndToEndStore.MemoryKeys()
    let (store, directory) = makeStore(keys)
    defer { cleanUp(directory) }
    _ = try store.start(user: "1221")
    expect(store.save(Data([1]), user: "1221"))
    try Data().write(to: markerURL(directory, "1221"))
    try store.forget(user: "1221")
    expect(!exists(stateURL(directory, "1221")))
    expect(!exists(markerURL(directory, "1221")))
    expect(try keys.key(for: "1221").isNew, "the key is gone")
}

private func theNamespaceIsADirectoryInsideTheBaseThatStartMakes() throws {
    let base = tempDirectory()
    defer { cleanUp(base) }
    for namespace in ["org.wisesip.messenger.expo", "../x", "a/b", "..", ""] {
        let store = EndToEndStore(namespace: namespace, base: base, keys: EndToEndStore.MemoryKeys())
        _ = try store.start(user: "1221")
        expect(store.save(Data([3]), user: "1221"), "namespace \(namespace.debugDescription)")
    }
    let inside = try FileManager.default.contentsOfDirectory(atPath: base.path)
    expect(inside.contains("org.wisesip.messenger.expo"), "a plain namespace is the directory's name")
    expect(inside.count == 5, "one directory per namespace, all inside the base")
    expect(try FileManager.default.contentsOfDirectory(atPath: base.deletingLastPathComponent().path).contains(base.lastPathComponent))
}

// MARK: - Runner

private let tests: [(String, @Sendable () throws -> Void)] = [
    ("StateFile: save, load and remove round trip", saveLoadRemoveRoundTrip),
    ("StateFile: a file that cannot be read is not taken for a missing one", aFileThatCannotBeReadIsNotTakenForAMissingOne),
    ("StateFile: the write is atomic, and on iOS protected until the first unlock", theWriteIsAtomicAndOniOSProtectedUntilFirstUnlock),
    ("StateFile: a hundred concurrent saves leave one whole blob", hundredConcurrentSavesLeaveOneWholeBlob),
    ("StateFile: a save to a read-only directory returns false", saveToReadOnlyDirectoryReturnsFalse),
    ("StateFile: remove says whether the file is gone", removeSaysWhetherTheFileIsGone),
    ("StateFile: a user name cannot escape the directory", userNameCannotEscapeTheDirectory),
    ("StateFile: different users get different files", differentUsersGetDifferentFiles),
    ("Keychain: an added item is readable after the first unlock, on this device only", anAddedItemIsReadableAfterFirstUnlockOnThisDeviceOnly),
    ("Keychain: an update also sets the accessibility of an older item", anUpdateAlsoSetsTheAccessibilityOfAnOlderItem),
    ("Keychain: only iOS uses the data-protection keychain", onlyIOSUsesTheDataProtectionKeychain),
    ("Keychain: the Keychain keeps one key per user and forgets it on remove", theKeychainKeepsOneKeyAndForgetsItOnRemove),
    ("Keys: a memory key store behaves like the Keychain", aMemoryKeyStoreBehavesLikeTheKeychain),
    ("Store: the first start makes a key and has no state and no notice", theFirstStartMakesAKeyAndHasNoStateAndNoNotice),
    ("Store: a restart loads the saved state with the same key", aRestartLoadsTheSavedStateWithTheSameKey),
    ("Store: a new key with a state file deletes the file and is a new identity", aNewKeyWithAStateFileDeletesTheFileAndIsANewIdentity),
    ("Store: an unreadable state file is refused, kept, and makes no key", anUnreadableStateFileIsRefusedKeptAndMakesNoKey),
    ("Store: a failed save deletes the file and the next start is clean", aFailedSaveDeletesTheFileAndTheNextStartIsClean),
    ("Store: a stale marker outlives the store and blocks until the file can be deleted", aStaleMarkerOutlivesTheStoreAndBlocksUntilTheFileCanBeDeleted),
    ("Store: a stale user stays blocked in this run when no marker can be written", aStaleUserStaysBlockedInThisRunWhenNoMarkerCanBeWritten),
    ("Store: a lost key's state that cannot be deleted refuses the start and keeps no key", aLostKeysStateThatCannotBeDeletedRefusesTheStartAndKeepsNoKeySoALaterStartTriesAgain),
    ("Store: when the new key cannot be removed either, the old state is marked stale", whenTheNewKeyCannotBeRemovedEitherTheOldStateIsMarkedStaleAndNeverLoaded),
    ("Store: forget removes the key, the state and the marker", forgetRemovesTheKeyTheStateAndTheMarker),
    ("Store: the namespace is a directory inside the base that start makes", theNamespaceIsADirectoryInsideTheBaseThatStartMakes),
]

@main struct EndToEndStoreTests {
    static func main() {
        var failed = 0
        for (name, test) in tests {
            current = name
            let before = failures.count
            do { try test() } catch { failures.append("\(name): threw \(error)") }
            if failures.count == before {
                print("PASS \(name)")
            } else {
                failed += 1
                print("FAIL \(name)")
                for failure in failures[before...] { print("  \(failure)") }
            }
        }
        print("\(tests.count - failed) passed, \(failed) failed, \(tests.count) total")
        exit(failed == 0 ? 0 : 1)
    }
}
