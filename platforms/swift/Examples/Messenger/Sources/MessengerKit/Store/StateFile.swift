import Foundation

/// The E2E state blob of each account, one file per user in `directory`. The SDK saves from a Core thread, so a
/// save never touches the main actor; the write is atomic and any thread may call it.
public struct StateFile: Sendable {
    private let directory: URL

    public init(directory: URL) { self.directory = directory }

    /// The user as lowercase hex of its UTF-8 bytes: no separator, dot or NUL can reach the file system.
    private func url(for user: String) -> URL {
        let name = user.utf8.map { String(format: "%02x", $0) }.joined()
        return directory.appendingPathComponent(name + ".state", isDirectory: false)
    }

    /// nil when the user has no file; throws when a file is there and cannot be read (an I/O or permission error), so the
    /// caller never takes an unreadable state for a missing one.
    public func load(user: String) throws -> Data? {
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
    public func save(_ blob: Data, user: String) -> Bool {
        do {
            try blob.write(to: url(for: user), options: Self.writeOptions)
            return true
        } catch {
            return false
        }
    }

    /// True when no file is left for the user (also when there was none); false when the delete failed.
    @discardableResult
    public func remove(user: String) -> Bool {
        let url = url(for: user)
        do {
            try FileManager.default.removeItem(at: url)
            return true
        } catch {
            return !FileManager.default.fileExists(atPath: url.path)
        }
    }
}
