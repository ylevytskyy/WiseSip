import Foundation
import WiseSip

/// The only place that touches `WiseSip.Accounts`: it runs the SDK's accounts, maps their events to `AppEvent` and
/// sends the app's texts. Proven by the live tests on the PBX.
@MainActor public final class LiveAccounts: AccountsControlling, ChatBackend {
    let accounts: Accounts
    /// The calls of the events, by the id the app knows them by (`LiveCalls` reads them).
    private(set) var calls: [CallHandleID: Call] = [:]
    private var answered: Set<CallHandleID> = []
    private var mint = CallHandleMint()

    public init(media: MediaOptions) throws {
        // As the Expo module does: without a tone, synthetic media would be silent.
        accounts = try Accounts(media: media, microphoneToneHz: media == .synthetic ? 440 : 0)
    }

    // MARK: AccountsControlling

    public func add(_ account: Phone.Account, endToEndKey: Data, state: Data?, save: @escaping @Sendable (Data) -> Void) async throws {
        try accounts.add(account, endToEnd: EndToEnd(key: endToEndKey, state: state, save: save))
    }

    public func remove(user: String) async {
        for account in accounts.list where account.user == user { await accounts.remove(account) }
        dropCalls(of: user)
    }

    /// A phone that went without `.ended` events leaves no call in memory.
    private func dropCalls(of user: String) {
        for id in mint.forgetCalls(of: user) {
            calls[id] = nil
            answered.remove(id)
        }
    }

    /// Stops every phone and the Bridge; the event stream ends. Await it before the app exits.
    public func stop() async { await accounts.stop() }

    // MARK: Events

    /// The one loop over `Accounts.events`: each event, mapped, goes to `handle` on the main actor, until `stop()`.
    public func run(_ handle: @MainActor (AppEvent) -> Void) async {
        for await event in accounts.events {
            if let mapped = map(event) { handle(mapped) }
        }
    }

    func map(_ event: Accounts.Event) -> AppEvent? {
        let user = event.account.user
        switch event.kind {
        case let .registration(registration):
            if case .stopped = registration { dropCalls(of: user) }
            return .registration(user: user, Self.state(of: registration))
        case let .incoming(call):
            let id = remember(call, user: user)
            return .incoming(user: user, id)
        case let .call(call):
            return changed(call, user: user)
        case .mode:
            return nil
        case let .message(message):
            return Self.map(message, user: user)
        }
    }

    private func changed(_ call: Call, user: String) -> AppEvent {
        let id = remember(call, user: user)
        let phase = Self.phase(of: call.state, answered: answered.contains(id))
        if phase == .active { answered.insert(id) }
        return .callChanged(user: user, id, phase)
    }

    /// The call has ended and no screen shows it any more. Until then it is kept: its screen shows why it ended.
    func release(_ id: CallHandleID) {
        if let call = calls.removeValue(forKey: id) { mint.forget(call) }
        answered.remove(id)
    }

    func remember(_ call: Call, user: String) -> CallHandleID {
        let id = mint.handle(for: call, user: user)
        calls[id] = call
        return id
    }

    private static func state(of registration: Phone.Registration) -> RegistrationState {
        switch registration {
        case .registering: .registering
        case .registered: .registered
        case let .failed(_, reason): .failed(reason)
        case let .lost(reason): .failed(reason)
        case .stopped: .stopped
        }
    }

    private static func phase(of state: Call.State, answered: Bool) -> CallPhase {
        switch state {
        case .calling: .connecting
        case .ringing, .incoming: .ringing
        case .active: .active
        case .ended: .ended(answered: answered)
        }
    }

    /// `1002` from `sip:1002@host`, `sips:1002@host;x=y` and `1002@host`.
    static func user(of address: String) -> String {
        var text = Substring(address)
        for scheme in ["sips:", "sip:"] where text.lowercased().hasPrefix(scheme) { text = text.dropFirst(scheme.count) }
        return String(text.prefix { $0 != "@" && $0 != ";" && $0 != ">" })
    }

    private static func map(_ event: MessageEvent, user: String) -> AppEvent? {
        switch event {
        case let .received(message):
            guard let text = message.text else { return nil }
            return .received(user: user, from: Self.user(of: message.from), text: text, encrypted: message.isEncrypted)
        case let .delivered(id):
            return .delivered(user: user, id: id.rawValue)
        case let .trusted(peer, number):
            return .trusted(user: user, peer: Self.user(of: peer), safetyNumber: number)
        case let .keyChanged(peer, number):
            return .keyChanged(user: user, peer: Self.user(of: peer), safetyNumber: number)
        case let .undecryptable(peer):
            return .undecryptable(user: user, peer: Self.user(of: peer))
        }
    }

    // MARK: ChatBackend

    private func account(_ user: String) -> Phone.Account? { accounts.list.first { $0.user == user } }
    private func phone(_ user: String) -> Phone? { accounts.phones.first { $0.account?.user == user } }

    public func sendText(from user: String, to peer: String, text: String) async throws(SendError) -> UInt64 {
        guard let account = account(user) else { throw .invalidArgument }
        do {
            return try await accounts.sendMessage(from: account, to: peer, text: text).id.rawValue
        } catch let failure as MessageFailure {
            throw .failed(status: failure.status, reason: failure.reason)
        } catch let error as PhoneError {
            switch error {
            case .wrongState: throw .wrongState
            case .invalidArgument: throw .invalidArgument
            default: throw .other(String(describing: error))
            }
        } catch {
            throw .other(String(describing: type(of: error)))
        }
    }

    public func acceptIdentity(user: String, peer: String, safetyNumber: String) async throws {
        guard let phone = phone(user) else { throw PhoneError.invalidArgument }
        try await phone.acceptIdentity(of: peer, safetyNumber: safetyNumber)
    }

    public func rejectIdentity(user: String, peer: String, safetyNumber: String) async throws {
        guard let phone = phone(user) else { throw PhoneError.invalidArgument }
        try await phone.rejectIdentity(of: peer, safetyNumber: safetyNumber)
    }

    public func safetyNumber(user: String, peer: String) throws -> String {
        guard let phone = phone(user) else { throw PhoneError.invalidArgument }
        return try phone.safetyNumber(for: peer)
    }
}
