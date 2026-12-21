import Foundation
import Testing
@testable import MessengerKit

@Suite struct StateFileTests {
    private func tempDirectory() throws -> URL {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("statefile-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    @Test func saveLoadRemoveRoundTrip() throws {
        let directory = try tempDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let file = StateFile(directory: directory)
        #expect(try file.load(user: "1211") == nil)
        #expect(file.save(Data([1, 2, 3]), user: "1211"))
        #expect(try file.load(user: "1211") == Data([1, 2, 3]))
        #expect(try file.load(user: "1212") == nil)
        file.remove(user: "1211")
        #expect(try file.load(user: "1211") == nil)
    }

    @Test func aFileThatCannotBeReadIsNotTakenForAMissingOne() throws {
        let directory = try tempDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let file = StateFile(directory: directory)
        #expect(try file.load(user: "1211") == nil) // missing: nil, no error
        #expect(file.save(Data([1, 2, 3]), user: "1211"))
        let path = directory.appendingPathComponent("1211".utf8.map { String(format: "%02x", $0) }.joined() + ".state").path
        try FileManager.default.setAttributes([.posixPermissions: 0o000], ofItemAtPath: path)
        defer { try? FileManager.default.setAttributes([.posixPermissions: 0o644], ofItemAtPath: path) }
        #expect(throws: (any Error).self) { try file.load(user: "1211") }
    }

    @Test func theWriteIsAtomicAndOniOSProtectedUntilFirstUnlock() {
        let options = StateFile.writeOptions
        #expect(options.contains(.atomic))
        #if os(iOS)
        #expect(options.contains(.completeFileProtectionUntilFirstUserAuthentication))
        #endif
    }

    @Test func hundredConcurrentSavesLeaveOneWholeBlob() async throws {
        let directory = try tempDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let file = StateFile(directory: directory)
        let blobs = (0..<100).map { index in Data(repeating: UInt8(index), count: 64 * 1024) }
        await withTaskGroup(of: Void.self) { group in
            for blob in blobs {
                group.addTask { #expect(file.save(blob, user: "1211")) }
            }
        }
        let loaded = try #require(try file.load(user: "1211"))
        #expect(blobs.contains(loaded))
    }

    @Test func saveToReadOnlyDirectoryReturnsFalse() throws {
        let directory = try tempDirectory()
        defer {
            try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: directory.path)
            try? FileManager.default.removeItem(at: directory)
        }
        try FileManager.default.setAttributes([.posixPermissions: 0o500], ofItemAtPath: directory.path)
        #expect(StateFile(directory: directory).save(Data([9]), user: "1211") == false)
    }

    @Test func removeSaysWhetherTheFileIsGone() throws {
        let directory = try tempDirectory()
        defer {
            try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: directory.path)
            try? FileManager.default.removeItem(at: directory)
        }
        let file = StateFile(directory: directory)
        #expect(file.remove(user: "1211")) // nothing there: gone
        #expect(file.save(Data([1]), user: "1211"))
        #expect(file.remove(user: "1211"))
        #expect(try file.load(user: "1211") == nil)
        #expect(file.save(Data([2]), user: "1211"))
        try FileManager.default.setAttributes([.posixPermissions: 0o500], ofItemAtPath: directory.path)
        #expect(file.remove(user: "1211") == false)
        #expect(try file.load(user: "1211") == Data([2]))
    }

    @Test func userNameCannotEscapeTheDirectory() throws {
        let parent = try tempDirectory()
        defer { try? FileManager.default.removeItem(at: parent) }
        let directory = parent.appendingPathComponent("state")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let file = StateFile(directory: directory)
        for user in ["../x", "a/b", "..", "/etc/passwd", "x\u{0}y"] {
            #expect(file.save(Data([7]), user: user), "user \(user.debugDescription)")
            #expect(try file.load(user: user) == Data([7]))
        }
        let outside = try FileManager.default.contentsOfDirectory(atPath: parent.path)
        #expect(outside == ["state"])
        let inside = try FileManager.default.contentsOfDirectory(atPath: directory.path)
        #expect(inside.count == 5)
        #expect(inside.allSatisfy { !$0.contains("/") && $0 != ".." && $0 != "." })
    }

    @Test func differentUsersGetDifferentFiles() throws {
        let directory = try tempDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let file = StateFile(directory: directory)
        #expect(file.save(Data([1]), user: "a"))
        #expect(file.save(Data([2]), user: "b"))
        #expect(try file.load(user: "a") == Data([1]))
        #expect(try file.load(user: "b") == Data([2]))
    }
}
