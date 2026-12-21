#if os(iOS)
import Foundation
import Observation
import UIKit
import os
import WiseSip
import WiseSipCallKit

/// Which device the gateway has not yet confirmed as removed: set when a sign-out starts, cleared when the gateway answers.
/// The secret itself stays in the account store until then.
@MainActor protocol PendingDeleteFlagging: AnyObject {
    var deviceID: String? { get set }
    /// When the record was made, and how many removals the gateway has failed to confirm since.
    var since: Date? { get set }
    var failures: Int { get set }
}

@MainActor final class DefaultsPendingDelete: PendingDeleteFlagging {
    private let key = "org.wisesip.push.pending-delete"
    var deviceID: String? {
        get { UserDefaults.standard.string(forKey: key) }
        set { UserDefaults.standard.set(newValue, forKey: key) }
    }
    var since: Date? {
        get { UserDefaults.standard.object(forKey: key + ".since") as? Date }
        set { UserDefaults.standard.set(newValue, forKey: key + ".since") }
    }
    var failures: Int {
        get { UserDefaults.standard.integer(forKey: key + ".failures") }
        set { UserDefaults.standard.set(newValue, forKey: key + ".failures") }
    }
}

/// A phone that rings when the app is closed: the sign-in is kept at the Push Gateway, a VoIP push wakes the app, and the
/// call it announces is shown on the system's call screen. The one line a customer adds to the app's start:
/// `PushCalls.shared.install(gateway: URL(string: "https://gateway.example.com")!)`; then `signIn` when the user signs in.
@MainActor @Observable public final class PushCalls {
    public static let shared = PushCalls()

    /// The phone of the signed-in account; nil when no one is signed in or while the app sleeps (the phone is then
    /// unregistered, so that the gateway pushes).
    public private(set) var phone: Phone?

    /// How the phone gets its audio and pictures; set before `signIn` (the default is the microphone, the speaker, the camera).
    @ObservationIgnored public var media: MediaOptions = .automatic

    /// Why `signIn` or `install` failed.
    public enum Failure: Error, Equatable { case notInstalled, noPushToken }

    // What a test replaces.
    @ObservationIgnored var platform: PushPlatform = PushCalls.defaultPlatform
    @ObservationIgnored var topic: String? = Bundle.main.bundleIdentifier
    @ObservationIgnored var sandbox: Bool = PushCalls.defaultSandbox
    @ObservationIgnored var makePhone: (Phone.Account, MediaOptions) throws -> Phone = { account, media in
        try Phone(account: account, media: media)
    }
    @ObservationIgnored var isInBackground: () -> Bool = { UIApplication.shared.applicationState == .background }
    @ObservationIgnored var tokenWait: Duration = .seconds(15)
    @ObservationIgnored var pendingDelete: any PendingDeleteFlagging = DefaultsPendingDelete()

    private static let log = Logger(subsystem: "org.wisesip.push", category: "pending-delete")
    /// A removal the gateway does not confirm stops blocking after this many failed tries, or this long.
    private static let pendingDeleteMaxFailures = 5
    private static let pendingDeleteMaxAge: TimeInterval = 7 * 24 * 3600

    @ObservationIgnored private var gatewayURL: URL?
    @ObservationIgnored private var client: (any GatewayClienting)?
    @ObservationIgnored private var registry: (any PushRegistering)?
    @ObservationIgnored private var store: (any AccountStoring)?
    @ObservationIgnored private var screen: SystemCallController?
    @ObservationIgnored private var coordinator: WakeCoordinator?
    @ObservationIgnored private var lifecycle: AppLifecycle?
    @ObservationIgnored private var tokenWaiters: [CheckedContinuation<String?, Never>] = []
    @ObservationIgnored private var watching: Task<Void, Never>?

    #if targetEnvironment(simulator)
    private static let defaultPlatform = PushPlatform.webhook
    #else
    private static let defaultPlatform = PushPlatform.apns
    #endif
    #if DEBUG
    private static let defaultSandbox = true
    #else
    private static let defaultSandbox = false
    #endif

    init() {}

    // MARK: Start

    /// Once, at the app's launch (also when the system launches the app to deliver a push).
    /// `gateway` must be HTTPS (plain http only to `localhost` or `127.0.0.1` in a debug build); with any other address
    /// `signIn` throws a `GatewayError` before a request leaves.
    public func install(gateway: URL, callKit: CallKitConfiguration = .init()) {
        install(
            gateway: gateway, client: GatewayClient(baseURL: gateway), registry: PushKitRegistry(),
            store: KeychainAccountStore(), screen: .system(callKit), lifecycle: true)
    }

    #if targetEnvironment(simulator)
    /// `install` for the simulator without CallKit: the simulator ends a call that CallKit shows and the app answered,
    /// after about a second, so a run on it that must keep the call leaves the system's screen out.
    public func installWithoutCallKit(gateway: URL) {
        install(
            gateway: gateway, client: GatewayClient(baseURL: gateway), registry: PushKitRegistry(),
            store: KeychainAccountStore(), screen: .silent(), lifecycle: true)
    }
    #endif

    func install(
        gateway: URL, client: any GatewayClienting, registry: any PushRegistering, store: any AccountStoring,
        screen: SystemCallController, lifecycle: Bool, giveUpAfter: Duration = .seconds(10),
        sleep: @escaping @Sendable (Duration) async -> Void = { try? await Task.sleep(for: $0) }
    ) {
        gatewayURL = gateway
        self.client = client
        self.registry = registry
        self.store = store
        self.screen = screen
        coordinator = WakeCoordinator(
            screen: screen, ensurePhone: { [weak self] in self?.wakePhone() }, giveUpAfter: giveUpAfter, sleep: sleep,
            onGaveUp: { [weak self] in self?.sleepIfInBackground() })
        registry.onToken = { [weak self] token in self?.tokenArrived(token) }
        registry.onPush = { [weak self] push in await self?.coordinator?.handle(push) }
        registry.start()
        if lifecycle {
            self.lifecycle = AppLifecycle(
                onBackground: { [weak self] in await self?.enterBackground() }, onActive: { [weak self] in self?.becomeActive() })
        }
        if !isInBackground() { startStoredPhone() }
        Task { await finishPendingDelete() }
    }

    #if targetEnvironment(simulator)
    /// Delivers `payload` as PushKit would (the simulator gets no VoIP push): the gateway's push JSON.
    public func handleSimulatedPush(_ payload: [String: Any]) {
        let push = WakePush(payload: payload)
        Task { await coordinator?.handle(push) }
    }
    #endif

    // MARK: Sign in and out

    /// Enrols the account at the gateway (HTTPS), keeps it in the Keychain and starts its phone, whose outbound proxy is
    /// the gateway. Returns at once: the phone registers on its own (`Phone.registration`). Throws `GatewayError` when the
    /// gateway refuses (a wrong password is a 401) and stores nothing then.
    public func signIn(_ account: Phone.Account) async throws -> Phone {
        guard let client, let store, let gatewayURL else { throw Failure.notInstalled }
        // A sign-out the gateway has not confirmed comes first: its secret is in the store, which this sign-in replaces.
        guard await finishPendingDelete() else {
            throw GatewayError(status: nil, reason: "the previous sign-out is not confirmed by the gateway yet")
        }
        let token = platform == .webhook ? "simulator" : try await currentToken()
        let enrolment = try await client.enrol(
            account: account.user, password: account.password, platform: platform, token: token, topic: topic,
            sandbox: sandbox)
        var signed = account
        signed.outboundProxy = enrolment.sipProxy
        do {
            try store.save(
                StoredSignIn(
                    account: signed, gateway: gatewayURL, deviceID: enrolment.deviceID, secret: enrolment.secret, token: token))
        } catch {
            try? await client.delete(deviceID: enrolment.deviceID, secret: enrolment.secret)
            throw error
        }
        await stopPhone()
        return try startPhone(signed)
    }

    /// Stops the phone and deletes the device at the gateway. What the Keychain holds is cleared once the gateway has
    /// confirmed; when it does not (no network, a 5xx) the secret stays with a pending-delete record, and the next launch,
    /// the app becoming active or the next `signIn` retries, until the gateway answers.
    public func signOut() async {
        // Marked before anything suspends: while the phone stops, the app becoming active must not start it again.
        let loaded: StoredSignIn?
        do { loaded = try store?.load() } catch {
            // Unreadable is not empty: whatever record there is stays, and the next try reads the store again.
            await stopPhone()
            return
        }
        guard let stored = loaded else {
            pendingDelete.deviceID = nil
            await stopPhone()
            return
        }
        pendingDelete.deviceID = stored.deviceID
        pendingDelete.since = Date()
        pendingDelete.failures = 0
        await stopPhone()
        await finishPendingDelete()
    }

    /// Retries the removal the gateway has not confirmed. True when none is pending any more. The gateway's 403 and 404
    /// (no such device, or not this secret) are final: there is nothing more to remove with this secret.
    @discardableResult
    private func finishPendingDelete() async -> Bool {
        guard let id = pendingDelete.deviceID else { return true }
        let loaded: StoredSignIn?
        do { loaded = try store?.load() } catch { return false }
        guard let stored = loaded, stored.deviceID == id, let client else {
            pendingDelete.deviceID = nil
            return true
        }
        if pendingDelete.since == nil { pendingDelete.since = Date() }
        if pendingDelete.failures >= Self.pendingDeleteMaxFailures
            || Date().timeIntervalSince(pendingDelete.since ?? Date()) > Self.pendingDeleteMaxAge
        {
            // The gateway has not confirmed for too long: the sign-out is final on this phone, the device may stay at the
            // gateway. The log names the device, never its secret.
            Self.log.warning("giving up the removal of device \(id, privacy: .public) at the gateway after \(self.pendingDelete.failures) failed tries")
            do { try store?.clear() } catch { return false }
            pendingDelete.deviceID = nil
            return true
        }
        do {
            try await client.delete(deviceID: stored.deviceID, secret: stored.secret)
        } catch let error as GatewayError where error.status == 403 || error.status == 404 {
            // Gone already, or not ours to remove.
        } catch {
            if pendingDelete.deviceID == id { pendingDelete.failures += 1 }
            return false
        }
        // The call suspended: a sign-in newer than the one it started with may be in the store by now. Only what it
        // removed is cleared.
        let current: StoredSignIn?
        do { current = try store?.load() } catch { return false }
        if current?.deviceID == id { try? store?.clear() }
        if pendingDelete.deviceID == id { pendingDelete.deviceID = nil }
        return pendingDelete.deviceID == nil
    }

    // MARK: The phone

    private func startStoredPhone() {
        guard phone == nil, pendingDelete.deviceID == nil, let stored = try? store?.load() else { return }
        _ = try? startPhone(stored.account)
    }

    @discardableResult
    private func startPhone(_ account: Phone.Account) throws -> Phone {
        let phone = try makePhone(account, media)
        self.phone = phone
        screen?.attach(phone: phone)
        watch(phone)
        return phone
    }

    private func stopPhone() async {
        watching?.cancel()
        watching = nil
        guard let phone else { return }
        self.phone = nil
        await phone.stop()
    }

    /// A push needs the phone: it exists and registers.
    private func wakePhone() { startStoredPhone() }

    /// In the background a phone with no call is unregistered, which is what makes the gateway push for the next call.
    private func enterBackground() async {
        guard let phone, phone.calls.isEmpty else { return }
        await stopPhone()
    }

    private func becomeActive() {
        startStoredPhone()
        Task { await finishPendingDelete() }
    }

    private func sleepIfInBackground() {
        guard isInBackground() else { return }
        Task { await enterBackground() }
    }

    /// A call that ends while the app is in the background: nothing keeps the phone awake any more.
    private func watch(_ phone: Phone) {
        watching?.cancel()
        watching = Task { @MainActor [weak self, weak phone] in
            var hadCall = false
            while !Task.isCancelled {
                guard let phone, let self else { return }
                if !phone.calls.isEmpty { hadCall = true } else if hadCall {
                    if self.isInBackground() { await self.enterBackground() }
                    return
                }
                try? await Task.sleep(for: .milliseconds(250))
            }
        }
    }

    // MARK: The token

    private func currentToken() async throws -> String {
        if let token = registry?.token { return token }
        let wait = tokenWait
        Task { [weak self] in
            try? await Task.sleep(for: wait)
            self?.tokenArrived(nil)
        }
        guard let token = await withCheckedContinuation({ tokenWaiters.append($0) }) else { throw Failure.noPushToken }
        return token
    }

    private func tokenArrived(_ token: String?) {
        let waiters = tokenWaiters
        tokenWaiters = []
        for waiter in waiters { waiter.resume(returning: token) }
        guard let token, platform != .webhook, var stored = try? store?.load(), stored.token != token, let client else { return }
        Task { @MainActor in
            do {
                try await client.updateToken(deviceID: stored.deviceID, secret: stored.secret, token: token)
                stored.token = token
                try store?.save(stored)
            } catch {}
        }
    }
}
#endif
