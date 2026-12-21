import Foundation
import WiseSip

/// `CallControlling` over the SDK's `Accounts`, and the views' way to the SDK `Call` of a `CallHandleID`. The app
/// shows the SDK's own call screens (no CallKit). Proven by the live gate (slice 4.11), never by a fake.
@MainActor public final class LiveCalls: CallControlling {
    private let live: LiveAccounts

    init(_ live: LiveAccounts) { self.live = live }

    /// The SDK call of a call the app knows (nil once it has ended and left the screen).
    public func call(for id: CallHandleID) -> Call? { live.calls[id] }

    public func dial(from user: String, to peer: String, video: Bool) async throws -> CallHandleID {
        guard let account = live.accounts.list.first(where: { $0.user == user }) else { throw PhoneError.invalidArgument }
        // `startCall`, not `dial`: it returns the call at once, so the call screen shows while it connects.
        let call = try live.accounts.startCall(from: account, to: peer, video: video)
        return live.remember(call, user: user)
    }

    public func answer(_ id: CallHandleID, video: Bool) throws {
        guard let call = live.calls[id] else { throw PhoneError.noSuchCall }
        try call.answer(video: video)
    }

    /// Ends a call; a call that still rings is declined.
    public func hangUp(_ id: CallHandleID) throws {
        guard let call = live.calls[id] else { throw PhoneError.noSuchCall }
        if call.state == .incoming { try call.decline() } else { try call.hangUp() }
    }

    public func release(_ id: CallHandleID) { live.release(id) }

    public func details(of id: CallHandleID) -> CallDetails? {
        live.calls[id].map { CallDetails(peer: LiveAccounts.user(of: $0.remote), video: $0.hasVideo) }
    }
}

/// Makes the handle of an SDK call. The handle follows the call object (the SDK's `Call` is a class), not an account or
/// the Core's call id: the Core numbers calls from 1 for each phone, and the events of a removed phone can still be
/// buffered when its account is added again, so only the object tells which phone's call an event is about. A handle
/// is never reused within the app's run (a counter that only grows). The mint holds the object until `forget`, so
/// its `ObjectIdentifier` cannot be recycled by another call.
struct CallHandleMint {
    private var next = 0
    private var handles: [ObjectIdentifier: (object: AnyObject, id: CallHandleID, user: String)] = [:]

    mutating func handle(for call: AnyObject, user: String) -> CallHandleID {
        if let known = handles[ObjectIdentifier(call)] { return known.id }
        next += 1
        let id = CallHandleID("\(user)#\(next)")
        handles[ObjectIdentifier(call)] = (call, id, user)
        return id
    }

    /// The call has ended: drop the object.
    mutating func forget(_ call: AnyObject) { handles[ObjectIdentifier(call)] = nil }

    /// The account's phone is gone (removed or stopped) and its calls may never get an `.ended` event: drop every
    /// call of the account and return their handles, so the caller can drop its own entries.
    mutating func forgetCalls(of user: String) -> [CallHandleID] {
        let gone = handles.filter { $0.value.user == user }
        for key in gone.keys { handles[key] = nil }
        return gone.values.map(\.id).sorted { $0.rawValue < $1.rawValue }
    }
}
