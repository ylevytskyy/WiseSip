import Foundation

/// The end-to-end text of a phone: the app's key, the state it saved last, and where the SDK hands each new state.
///
/// The SDK saves nothing and logs nothing: the key and the state are the app's. `description`, `debugDescription` and the
/// mirror (`dump`, the debugger) show their lengths only.
public struct EndToEnd: Sendable, CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    let key: Data
    let state: Data?
    let save: @Sendable (Data) -> Void

    /// - Parameters:
    ///   - key: exactly 32 bytes, the app's own; it seals the state. Any other length makes the start throw
    ///     `PhoneError.invalidArgument`.
    ///   - state: the last blob `save` was given for this key; nil for a new identity. A blob that is empty, damaged or made
    ///     with another key makes the start throw `.invalidArgument`.
    ///   - save: called with each new state, on a thread of the Core, inside its event callback, and the Core sends nothing
    ///     that depends on the state until it returns: keep the blob (to a file, the keychain) before you return. It must
    ///     return quickly, must not call the phone (the Core answers `PhoneError.inCallback`) and must not wait for the main
    ///     actor, or a send, a decision (`acceptIdentity`, `rejectIdentity`) or a synchronous call on the main actor
    ///     (`safetyNumber(for:)`, `exportEndToEndState()`), each of which waits for it, would never finish.
    public init(key: Data, state: Data?, save: @escaping @Sendable (Data) -> Void) {
        self.key = key
        self.state = state
        self.save = save
    }

    public var description: String {
        "EndToEnd(key: \(key.count) bytes, state: \(state.map { "\($0.count) bytes" } ?? "none"))"
    }

    public var debugDescription: String { description }

    public var customMirror: Mirror {
        Mirror(self, children: ["keyLength": key.count, "stateLength": state?.count as Any])
    }
}
