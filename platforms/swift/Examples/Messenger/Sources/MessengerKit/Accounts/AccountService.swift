import Foundation
import Observation
import SwiftData
import WiseSip

/// What the service needs of the SDK's accounts; `LiveAccounts` is the app's, a fake the tests'.
@MainActor public protocol AccountsControlling: AnyObject {
    func add(_ account: Phone.Account, endToEndKey: Data, state: Data?, save: @escaping @Sendable (Data) -> Void) async throws
    func remove(user: String) async
}

public enum AccountServiceError: Error, Equatable, Sendable {
    /// Another stored profile has this user (on any domain).
    case duplicateUser(String)
    /// The account's old state file could not be deleted after a failed save: it stays stopped until it can be.
    case stateFileLocked
    case stateFileUnreadable
}

/// Something the user should be told about an account.
public enum AccountNotice: Equatable, Sendable {
    /// The Keychain had lost the account's end-to-end key: it started with a new identity and without its old state.
    /// Contacts see a key change.
    case newIdentity
}

/// The accounts of the app: profiles in SwiftData, secrets in the `SecretStore`, the E2E state in `StateFile`, and the
/// running accounts in `AccountsControlling`. The one writer of `AccountProfile`.
@MainActor @Observable public final class AccountService {
    /// The failure reason of a message that was still `sending` when the app quit.
    public static let quitBeforeOutcome = "the app quit before the outcome"
    /// The failure of an account whose E2E state could not be written.
    public static let stateUnreadable = "the end-to-end state file could not be read; the account is stopped and the file is kept. Try starting it again"
    public static let stateSaveFailed = "the end-to-end state could not be saved; the next start uses a new identity and your contacts will see a key change"

    @ObservationIgnored private let accounts: AccountsControlling
    @ObservationIgnored private let secrets: SecretStore
    @ObservationIgnored private let stateFile: StateFile
    @ObservationIgnored private let context: ModelContext
    @ObservationIgnored private let caDirectory: URL?
    /// The media encryption and ICE of every account this service starts from now on. Not in the profiles: the app has no screen for them.
    @ObservationIgnored public var mediaEncryption = Phone.MediaEncryption.off
    @ObservationIgnored public var keyExchange = Phone.KeyExchange.sdes
    @ObservationIgnored public var ice = Phone.ICE.off
    @ObservationIgnored public var iceServers: [Phone.ICEServer] = []
    /// Whether those accounts follow network changes.
    @ObservationIgnored public var followsNetworkChanges = false
    @ObservationIgnored private let accountRemoved: (@MainActor (String) -> Void)?
    /// The account each user was last added with: what a later edit is compared with.
    @ObservationIgnored private var running: [String: Phone.Account] = [:]
    @ObservationIgnored private var restored = false
    /// Users whose remove is in flight.
    @ObservationIgnored private var removing: Set<String> = []
    /// Users whose state could not be saved and whose old state file could not be deleted either: the file lags the Core's
    /// state, so the account is not started until the file is gone (or the account is removed).
    @ObservationIgnored private var staleState: Set<String> = []
    private var statuses: [String: RegistrationState] = [:]
    private var notices: [String: AccountNotice] = [:]

    /// `caDirectory`: where the profiles' CA files (`caFileName`) are; nil means no profile has one. `accountRemoved`: told
    /// the user of each account `remove` deleted, so the chat service drops what it holds in memory for it.
    public init(accounts: AccountsControlling, secrets: SecretStore, stateFile: StateFile, context: ModelContext,
                caDirectory: URL? = nil, accountRemoved: (@MainActor (String) -> Void)? = nil) {
        self.accountRemoved = accountRemoved
        self.accounts = accounts
        self.secrets = secrets
        self.stateFile = stateFile
        self.context = context
        self.caDirectory = caDirectory
    }

    /// A profile as the app makes it: TLS on 5061, registering.
    public static func newProfile(user: String, domain: String) -> AccountProfile {
        AccountProfile(user: user, domain: domain, port: 5061, transportRaw: "tls", registers: true)
    }

    // MARK: Events

    public func handle(_ event: AppEvent) {
        if case let .registration(user, state) = event { statuses[user] = state }
    }

    public func status(of user: String) -> RegistrationState { statuses[user] ?? .stopped }

    public func notice(of user: String) -> AccountNotice? { notices[user] }

    public func dismissNotice(of user: String) { notices[user] = nil }

    // MARK: Profiles

    /// Stores the profile and its password; a registering profile is added to the SDK, and removed first when it runs
    /// with other settings (a new domain, port, transport, CA or password).
    /// Throws `duplicateUser` when another stored profile has the same user: profiles, Keychain items and state files
    /// are keyed by user alone, so a second domain for one user would overwrite the first one's secrets.
    public func save(_ profile: AccountProfile, password: String) async throws {
        if storedProfiles().contains(where: { $0 !== profile && $0.user == profile.user }) {
            throw AccountServiceError.duplicateUser(profile.user)
        }
        try secrets.setPassword(password, for: profile.user)
        if !isStored(profile) { context.insert(profile) }
        try context.save()
        guard profile.registers else {
            // Registers was switched off in the editor: a running account stops.
            if running[profile.user] != nil { await stop(user: profile.user) }
            return
        }
        let account = makeAccount(profile, password: password)
        if let current = running[profile.user] {
            if current == account { return }
            await stop(user: profile.user)
        }
        try await start(account)
    }

    public func setRegisters(_ on: Bool, for profile: AccountProfile) async throws {
        profile.registers = on
        try context.save()
        if on {
            guard running[profile.user] == nil else { return }
            guard let password = secrets.password(for: profile.user) else { return }
            try await start(makeAccount(profile, password: password))
        } else {
            await stop(user: profile.user)
        }
    }

    /// The account first, so nothing writes its state any more; then the password, key and state file; last the
    /// profile with its chats, messages, calls and CA file. The profile goes last on purpose: when deleting the secrets
    /// fails, it is still listed in Settings, so the user can retry the removal (nothing is orphaned without a UI).
    /// A second remove of a user already being removed does nothing.
    public func remove(_ profile: AccountProfile) async throws {
        let user = profile.user
        guard removing.insert(user).inserted else { return }
        defer { removing.remove(user) }
        await stop(user: user)
        try secrets.removeAll(for: user)
        stateFile.remove(user: user)
        for chat in (try? context.fetch(FetchDescriptor<Chat>())) ?? [] where chat.accountUser == user {
            context.delete(chat) // its messages go with it (cascade)
        }
        for call in (try? context.fetch(FetchDescriptor<CallRecord>())) ?? [] where call.accountUser == user {
            context.delete(call)
        }
        context.delete(profile)
        try context.save()
        // A CA file another profile still names stays.
        if let name = profile.caFileName, let caDirectory,
           !storedProfiles().contains(where: { $0.caFileName == name }) {
            try? FileManager.default.removeItem(at: caDirectory.appendingPathComponent(name))
        }
        statuses[user] = nil
        notices[user] = nil
        staleState.remove(user)
        accountRemoved?(user)
    }

    /// Adds every profile that registers; a message left `sending` by a quit has no outcome any more, so it is `failed`.
    /// Runs once: every window of the app asks for it, and a second run would re-add running accounts and fail texts
    /// that are still in flight.
    public func restoreAtLaunch() async {
        guard !restored else { return }
        restored = true
        for message in (try? context.fetch(FetchDescriptor<ChatMessage>())) ?? [] where message.state == .sending {
            message.state = .failed
            message.failureReason = Self.quitBeforeOutcome
        }
        try? context.save()
        for profile in (try? context.fetch(FetchDescriptor<AccountProfile>())) ?? [] where profile.registers && running[profile.user] == nil {
            guard let password = secrets.password(for: profile.user) else {
                statuses[profile.user] = .failed("no password")
                continue
            }
            do { try await start(makeAccount(profile, password: password)) } catch { /* start recorded the status */ }
        }
    }

    // MARK: Inside

    private func storedProfiles() -> [AccountProfile] {
        (try? context.fetch(FetchDescriptor<AccountProfile>())) ?? []
    }

    private func isStored(_ profile: AccountProfile) -> Bool {
        storedProfiles().contains { $0 === profile }
    }

    private func makeAccount(_ profile: AccountProfile, password: String) -> Phone.Account {
        let transport: Phone.Transport = switch profile.transportRaw {
        case "tcp": .tcp
        case "udp": .udp
        default: .tls
        }
        let caFile = profile.caFileName.flatMap { name in caDirectory?.appendingPathComponent(name).path }
        return Phone.Account(user: profile.user, password: password, domain: profile.domain, port: profile.port,
                             transport: transport, caFile: caFile, mediaEncryption: mediaEncryption, keyExchange: keyExchange,
                             ice: ice, iceServers: iceServers, followsNetworkChanges: followsNetworkChanges)
    }

    private func start(_ account: Phone.Account) async throws {
        let user = account.user
        let stateFile = stateFile
        // After a failed save whose delete failed too, the old file lags the Core: start once it can be deleted.
        if staleState.contains(user) {
            guard stateFile.remove(user: user) else {
                statuses[user] = .failed(Self.stateSaveFailed)
                throw AccountServiceError.stateFileLocked
            }
            staleState.remove(user)
        }
        do {
            // An unreadable file fails the start and is never deleted or overwritten (the same as a locked Keychain).
            // Read before the key is made: a key stored by a start that then fails would count as the old file's key at the next one.
            let saved: Data?
            do { saved = try stateFile.load(user: user) } catch { throw AccountServiceError.stateFileUnreadable }
            let key = try secrets.endToEndKey(for: user)
            // A key made just now (the first start of an account makes one too, with no file) cannot open an old state file: the file is dropped and the account starts as a new
            // identity (its contacts see a key change), and the user is told.
            if key.isNew, saved != nil {
                // The file left beside the new key would be loaded with it at every later start (and refused by the Core): while it
                // cannot be deleted, the key goes too, so the next start meets the same case again; if even that fails, the file is stale.
                guard stateFile.remove(user: user) else {
                    if (try? secrets.removeEndToEndKey(for: user)) == nil { staleState.insert(user) }
                    throw AccountServiceError.stateFileLocked
                }
                notices[user] = .newIdentity
            }
            statuses[user] = .registering
            try await accounts.add(account, endToEndKey: key.data, state: key.isNew ? nil : saved,
                                   save: { [weak self] blob in
                                    if stateFile.save(blob, user: user) { return }
                                    // The Core goes on right after the hook: the file would fall behind the ratchet. Stop the account.
                                    Task { @MainActor in await self?.stateSaveFailed(account) }
                                })
            running[user] = account
        } catch {
            switch error as? AccountServiceError {
            case .stateFileUnreadable: statuses[user] = .failed(Self.stateUnreadable)
            case .stateFileLocked: statuses[user] = .failed(Self.stateSaveFailed)
            default: statuses[user] = .failed(String(describing: error))
            }
            throw error
        }
    }

    /// A state save failed while `account` ran: stops it, deletes its state file and leaves the error as its status (a
    /// later restart of the same user is not touched). When the delete fails too, the user stays stopped until it works.
    private func stateSaveFailed(_ account: Phone.Account) async {
        guard running[account.user] == account else { return }
        await stop(user: account.user)
        statuses[account.user] = .failed(Self.stateSaveFailed)
        // The file lags the ratchet: a later start must not load it. Deleted, the next start is a new identity.
        if !stateFile.remove(user: account.user) { staleState.insert(account.user) }
    }

    private func stop(user: String) async {
        await accounts.remove(user: user)
        running[user] = nil
        statuses[user] = .stopped
    }
}
