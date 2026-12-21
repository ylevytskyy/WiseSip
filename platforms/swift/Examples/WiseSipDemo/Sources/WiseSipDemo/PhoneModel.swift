import AVFoundation
import AppKit
import CoreImage
import CoreVideo
import Foundation
import Observation
import WiseSip
import WiseSipDemoKit

/// Counts what the media callbacks deliver in the current call; written on Core threads.
final class MediaCounters: @unchecked Sendable {
    private let lock = NSLock()
    private var video = 0
    private var audio = 0
    private var peak: Int16 = 0
    private var newest: CVPixelBuffer?

    func reset() { lock.withLock { video = 0; audio = 0; peak = 0; newest = nil } }
    func addVideo(_ picture: CVPixelBuffer) { lock.withLock { video += 1; newest = picture } }
    func addAudio(_ buffer: AVAudioPCMBuffer) {
        var top: Int16 = 0
        if let samples = buffer.int16ChannelData?[0] {
            for index in 0..<Int(buffer.frameLength) {
                let s = samples[index]
                top = max(top, s == .min ? .max : abs(s))
            }
        }
        lock.withLock { audio += 1; peak = max(peak, top) }
    }
    /// The loudest sample since the last call, 0 to 1.
    func takeLevel() -> Double {
        lock.withLock {
            let p = peak
            peak = 0
            return Double(p) / Double(Int16.max)
        }
    }
    var totals: (video: Int, audio: Int, newest: CVPixelBuffer?) { lock.withLock { (video, audio, newest) } }
}

/// What one call's pictures lead to: the renderer of the single-call stage, the counts, and (while the stage shows a
/// tile for each call) the newest picture as an image. Made for each active call; written on Core threads.
@MainActor
@Observable
final class CallMedia {
    let key: AccountKey
    /// nil for the preview tiles, which have no call.
    let call: Call?
    let renderer = VideoRenderer()
    @ObservationIgnored let counters = MediaCounters()
    /// The newest picture, kept only while `wantsPictures` is set.
    private(set) var picture: CGImage?
    private(set) var hasPicture = false
    @ObservationIgnored private let gate = PictureGate()
    @ObservationIgnored private var task: Task<Void, Never>?

    /// A tile draws the pictures itself (a layer of the renderer does not come out in a window capture).
    var wantsPictures: Bool {
        get { gate.wanted }
        set { gate.wanted = newValue }
    }

    init(key: AccountKey, call: Call) {
        self.key = key
        self.call = call
        let pictures = call.videoFrames
        let counters = self.counters
        let renderer = self.renderer
        let gate = self.gate
        task = Task.detached { [weak self] in
            for await frame in pictures {
                guard let buffer = frame.makePixelBuffer() else { continue }
                counters.addVideo(buffer)
                renderer.enqueue(buffer)
                let (first, wanted) = gate.arrived()
                let image = wanted ? Self.image(of: buffer) : nil
                if first || image != nil { await self?.show(image) }
            }
        }
    }

    #if DEBUG
    /// A tile with a fixed picture, for `WISESIP_DEMO_PREVIEW_TILES`.
    init(key: AccountKey, preview: CGImage?) {
        self.key = key
        call = nil
        picture = preview
        hasPicture = preview != nil
    }
    #endif

    private func show(_ image: CGImage?) {
        hasPicture = true
        if let image { picture = image }
    }

    func stop() {
        task?.cancel()
        task = nil
        renderer.clear()
    }

    nonisolated private static let context = CIContext()

    nonisolated private static func image(of buffer: CVPixelBuffer) -> CGImage? {
        context.createCGImage(CIImage(cvPixelBuffer: buffer), from: CGRect(
            x: 0, y: 0, width: CVPixelBufferGetWidth(buffer), height: CVPixelBufferGetHeight(buffer)))
    }
}

/// What the Core's thread and the main actor share about one call's pictures.
private final class PictureGate: @unchecked Sendable {
    private let lock = NSLock()
    private var isWanted = false
    private var seen = false
    private var last = DispatchTime(uptimeNanoseconds: 0)

    var wanted: Bool {
        get { lock.withLock { isWanted } }
        set { lock.withLock { isWanted = newValue } }
    }

    /// Whether this is the first picture, and whether to make an image of it now (about 15 a second at most).
    func arrived() -> (first: Bool, wanted: Bool) {
        lock.withLock {
            let first = !seen
            seen = true
            let now = DispatchTime.now()
            guard isWanted, now.uptimeNanoseconds &- last.uptimeNanoseconds >= 60_000_000 else { return (first, false) }
            last = now
            return (first, true)
        }
    }
}

/// One line of the event log.
struct LogEntry: Identifiable, Equatable {
    let id: Int
    let date: Date
    let kind: LogKind
    let text: String
}

/// A short notice over the stage; it leaves by itself. The view resolves `key` with the
/// `Localizer`, so a live language switch re-renders it.
struct Toast: Identifiable, Equatable {
    let id: Int
    let symbol: String
    let key: L10n
    let args: [String]
}

/// Why a `saveProfile` call did not produce a saved profile.
enum AccountSaveError: Error {
    case invalid([AccountValidationError])
    case refused(AccountRefusal)
    case storage
}

/// The calls of every account, newest first, and the call the stage shows.
struct CallLog {
    let records: [CallRecord]
    let current: CurrentCall?
    var missedCount: Int { records.filter { $0.outcome == .missed }.count }
}

@MainActor
@Observable
final class PhoneModel {
    let options: LaunchOptions
    let accountStore: AccountStore

    // Sign-in form: the selected profile, or the CLI account.
    var user = ""
    var password = ""
    var server = ""
    var portText = "5060"
    var tcp = false
    var outboundProxy = ""
    var showAccountEditor = false

    /// One per switched-on account, in the order they were switched on.
    private(set) var sessions: [AccountSession] = []
    /// The calls of all accounts, one row per account with a call.
    private(set) var board = CallBoard()
    /// The account the dialer calls from, by key; nil: the first switched-on one.
    var dialFromKey: AccountKey?

    var isEphemeralCLISession: Bool { options.isEphemeral }

    /// The saved profile the sign-in form starts from: the first one switched on, else the first.
    private var formProfile: AccountProfile? { accountStore.switchedOn.first ?? accountStore.profiles.first }

    /// The saved profile whose user and server the sign-in form shows now.
    private func profileInForm() -> AccountProfile? {
        let user = self.user.trimmingCharacters(in: .whitespacesAndNewlines)
        let domain = server.trimmingCharacters(in: .whitespacesAndNewlines)
        return accountStore.profiles.first { $0.user == user && $0.domain == domain }
    }

    // State shown by the views.
    private(set) var stats: CallStats?
    private(set) var statsHistory = StatsHistory()
    private(set) var logEntries: [LogEntry] = []
    /// The focus call has shown its first picture.
    var hasRemotePicture: Bool { focusMedia?.hasPicture ?? false }
    private(set) var callIsSynthetic = false
    /// The call sends the test tone, not the microphone.
    private(set) var callUsesTone = false
    /// How loud the far end is right now, 0 to 1.
    private(set) var remoteLevel = 0.0
    /// The digits sent as tones in the running call.
    private(set) var sentDigits = ""
    /// The Core's report line of the last answered call.
    private(set) var lastReport: String?
    private(set) var toast: Toast?
    /// The form's saved password is still being read; registering now would send, and save, an empty one.
    private(set) var isLoadingPassword = false
    /// Accounts whose call or answer waits for the camera and microphone permission.
    private(set) var startingCalls: Set<AccountKey> = []
    /// Accounts switched on whose phone is not made yet (password read, previous `Accounts` stopping).
    private(set) var opening: Set<AccountKey> = []
    var dialTarget = ""
    var useSyntheticSource: Bool
    var showSidebar = true
    var showInspector = true

    var isMuted = false {
        didSet { for session in sessions { session.phone.isMuted = isMuted } }
    }
    var isCameraEnabled = true {
        didSet { for session in sessions { session.phone.isCameraEnabled = isCameraEnabled } }
    }

    /// The pictures of each active call, by account.
    private(set) var media: [AccountKey: CallMedia] = [:]
    /// What the stage shows when no call is active.
    private let idleRenderer = VideoRenderer()
    /// The focus call's pictures (the single-call stage).
    var remoteRenderer: VideoRenderer { focusMedia?.renderer ?? idleRenderer }
    private var focusMedia: CallMedia? { board.focus.flatMap { media[$0.id] } }
    /// The calls the stage shows a tile of, in board order: every active call, once two or more have video.
    var tileRows: [CallRow] {
        let active = board.rows.filter { $0.phase == .active }
        return active.filter(\.video).count >= 2 ? active : []
    }
    var showsTiles: Bool { !tileRows.isEmpty }
    /// Any phone exists (registering, registered, or failed and not yet stopped).
    var hasPhone: Bool { !sessions.isEmpty }
    var isStartingCall: Bool { !startingCalls.isEmpty }

    /// The status before any phone, or after the last one went: a phone that could not start says so here.
    private var fallbackStatus = PhoneStatus()
    /// Every finished call of every account, with ids of its own.
    private var allCalls = CallHistory()

    @ObservationIgnored private var accounts: Accounts?
    @ObservationIgnored private var accountsStopping: Task<Void, Never>?
    /// Phones being taken out of `accounts`, by account: one of the same account waits for it.
    @ObservationIgnored private var removals: [AccountKey: Task<Void, Never>] = [:]
    @ObservationIgnored private var tickTask: Task<Void, Never>?
    /// The Bridge speaker's audio, and the level of the far end; the pictures are counted by each call's `CallMedia`.
    @ObservationIgnored private let counters = MediaCounters()
    @ObservationIgnored private var previewing = false
    /// The call whose pictures and stats are shown.
    @ObservationIgnored private var mediaCall: Call?
    /// `accounts` was made with the Core's tone and test pattern; set with it.
    @ObservationIgnored private var phoneIsSynthetic = false
    @ObservationIgnored private var passwordLoadGeneration = 0
    @ObservationIgnored private var autoCallDone = false
    @ObservationIgnored private var shuttingDown = false
    @ObservationIgnored private var lastCallsLine = ""
    @ObservationIgnored private weak var window: NSWindow?
    @ObservationIgnored private var logHandle: FileHandle?
    @ObservationIgnored private var nextLogId = 0
    @ObservationIgnored private var nextToastId = 0
    @ObservationIgnored private var toastTask: Task<Void, Never>?
    @ObservationIgnored private var ringTask: Task<Void, Never>?
    @ObservationIgnored private var attentionRequest: Int?

    init(options: LaunchOptions) {
        self.options = options
        // CLI account flags make an ephemeral session: its store must not read, migrate,
        // or persist the saved profiles and Keychain secrets.
        self.accountStore =
            options.isEphemeral
            ? .ephemeral()
            : AccountStore(defaults: UserDefaults.standard, secrets: KeychainSecretStore())
        useSyntheticSource = options.synthetic
        if let path = options.logFile {
            FileManager.default.createFile(atPath: path, contents: nil, attributes: nil)
            if !FileManager.default.fileExists(atPath: path) {
                FileManager.default.createFile(atPath: path, contents: Data())
            }
            logHandle = FileHandle(forWritingAtPath: path)
            _ = try? logHandle?.seekToEnd()
        }
        if options.isEphemeral { seedCLIAccounts() }
        loadAccount()
        log("WiseSipDemo started")
        // `--auto-register` with no account switched on registers the first one, for this launch only.
        let atLaunch = options.isEphemeral
            ? accountStore.switchedOn
            : accountStore.profilesToRegisterAtLaunch(autoRegister: options.autoRegister)
        for profile in atLaunch where !accountStore.isDuplicateOfEarlier(id: profile.id) { switchOn(profile) }
        if !isEphemeralCLISession { _ = loadSavedPassword() }
        #if DEBUG
        if let count = ProcessInfo.processInfo.environment["WISESIP_DEMO_PREVIEW_TILES"].flatMap(Int.init) {
            installPreviewTiles(count)
        }
        #endif
        if !options.script.isEmpty { Task { [weak self] in await self?.run(options.script) } }
    }

    #if DEBUG
    /// Debug builds only. `WISESIP_DEMO_PREVIEW_TILES=<2 to 4>`: the stage with that many calls that are not real (a fixed picture each, no
    /// phone), to look at a layout that needs more far ends than a test has accounts. Never set by the app itself.
    private func installPreviewTiles(_ count: Int) {
        guard (2...4).contains(count) else { return }
        previewing = true
        // Mode and video of each preview call: two with a picture, then one held and one audio call.
        let kinds: [(Accounts.Mode, Bool)] = [(.merged, true), (.merged, true), (.held, true), (.merged, false)]
        for index in 0..<count {
            let user = "preview\(index + 1)"
            let key = "\(user)@example.invalid"
            let (mode, video) = kinds[index]
            let name = ["Alice Moreau", "Bohdan Kovalenko", "Chen Wei", "Dana Okafor"][index]
            board.set(
                CallRow(
                    id: key, accountLabel: "11\(71 + index)@127.0.0.1", peer: name, direction: .incoming, phase: .active,
                    mode: mode, remoteHeld: false, video: video, answeredAt: Date().addingTimeInterval(-Double(20 + index * 7))),
                for: key)
            media[key] = CallMedia(key: key, preview: video ? Self.previewPicture(index) : nil)
        }
    }

    /// A 640x480 picture in a colour of its own, with a big number.
    private static func previewPicture(_ index: Int) -> CGImage? {
        let (width, height) = (640, 480)
        guard let context = CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { return nil }
        let hue = [0.58, 0.08, 0.35, 0.8][index % 4]
        let top = NSColor(hue: hue, saturation: 0.6, brightness: 0.9, alpha: 1).cgColor
        let bottom = NSColor(hue: hue, saturation: 0.8, brightness: 0.35, alpha: 1).cgColor
        if let gradient = CGGradient(colorsSpace: nil, colors: [top, bottom] as CFArray, locations: [0, 1]) {
            context.drawLinearGradient(
                gradient, start: CGPoint(x: 0, y: height), end: .zero, options: [])
        }
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: false)
        let text = NSAttributedString(
            string: "\(index + 1)",
            attributes: [.font: NSFont.systemFont(ofSize: 220, weight: .heavy), .foregroundColor: NSColor.white.withAlphaComponent(0.85)])
        let size = text.size()
        text.draw(at: CGPoint(x: (CGFloat(width) - size.width) / 2, y: (CGFloat(height) - size.height) / 2))
        NSGraphicsContext.restoreGraphicsState()
        return context.makeImage()
    }
    #endif

    // MARK: Account

    /// The CLI accounts, in the order given, in the ephemeral store; switched on only with `--auto-register`
    /// (a `--user` launch without it does not register by itself).
    private func seedCLIAccounts() {
        for account in options.cliAccounts {
            let draft = AccountDraft(
                user: account.user, password: account.password, domain: options.server ?? "",
                portText: String(options.port ?? 5060), transport: (options.tcp ?? false) ? .tcp : .udp,
                register: options.autoRegister)
            do { try accountStore.save(draft) } catch { log("account \(account.user) left out: \(error)", kind: .warning) }
        }
    }

    private func loadAccount() {
        if isEphemeralCLISession {
            user = options.user ?? ""
            password = options.password ?? ""
            server = options.server ?? ""
            portText = options.port.map(String.init) ?? "5060"
            tcp = options.tcp ?? false
            outboundProxy = ""
            return
        }
        if let profile = formProfile {
            applyProfileFields(profile, password: "")
        } else {
            clearAccountFields()
        }
    }

    /// Fills the sign-in form from a saved profile (its password follows from the Keychain).
    func fillForm(from id: UUID) {
        guard !isEphemeralCLISession, let profile = accountStore.profiles.first(where: { $0.id == id }) else { return }
        applyProfileFields(profile, password: "")
        _ = loadSavedPassword(for: id)
    }

    private func applyProfileFields(_ profile: AccountProfile, password: String) {
        user = profile.user
        self.password = password
        server = profile.domain
        portText = String(profile.port)
        tcp = profile.transport == .tcp
        outboundProxy = profile.outboundProxy ?? ""
    }

    private func clearAccountFields() {
        user = ""
        password = ""
        server = ""
        portText = "5060"
        tcp = false
        outboundProxy = ""
    }

    /// Reads the form profile's saved password into the form, off the main thread: the Keychain may hold
    /// the read behind a prompt (a rebuilt app has another signature), and the window must be there by then.
    /// Returns false when there is nothing to read.
    private func loadSavedPassword(then done: @escaping @MainActor () -> Void = {}) -> Bool {
        guard !isEphemeralCLISession, let profile = formProfile else { return false }
        return loadSavedPassword(for: profile.id, then: done)
    }

    private func loadSavedPassword(for profileID: UUID, then done: @escaping @MainActor () -> Void = {}) -> Bool {
        let keychainAccount = profileID.uuidString
        // A load that a newer load superseded lands silently: no flag change, no password, no `done`.
        passwordLoadGeneration += 1
        let generation = passwordLoadGeneration
        isLoadingPassword = true
        Task.detached { [weak self] in
            let loaded = Result { try Keychain.load(account: keychainAccount) }
            await MainActor.run {
                guard let self, self.passwordLoadGeneration == generation else { return }
                self.isLoadingPassword = false
                switch loaded {
                case .success(let saved):
                    // Only while the form still shows this profile.
                    if let profile = self.accountStore.profiles.first(where: { $0.id == profileID }),
                        self.user == profile.user, self.server == profile.domain
                    {
                        self.password = saved ?? ""
                    }
                case .failure(let error):
                    self.log("keychain read failed: \(error)", kind: .warning)
                }
                done()
            }
        }
        return true
    }

    /// A profile's saved password; the Keychain is read off the main thread, an ephemeral store in memory.
    func loadPassword(for id: UUID) async -> String {
        if isEphemeralCLISession { return ((try? accountStore.password(for: id)) ?? nil) ?? "" }
        let key = id.uuidString
        return await Task.detached {
            (try? Keychain.load(account: key)) ?? ""
        }.value
    }

    /// The register switches and the calls, as `RegistrationPolicy` decides on them.
    private var switchState: SwitchState {
        SwitchState(
            isEphemeralCLISession: isEphemeralCLISession,
            switchedOn: Set(accountStore.switchedOn.map(\.id)).union(sessions.compactMap(\.profileID)),
            withCall: Set(sessions.filter(\.hasCall).compactMap(\.profileID)))
    }

    func canModifyProfile(id: UUID?) -> Bool {
        RegistrationPolicy.canModify(profileID: id, in: switchState)
    }

    /// Turns the register switch of a profile on (it registers) or off (it unregisters); an account with a
    /// call is not switched off, and the refusal is told.
    func setRegister(_ on: Bool, for id: UUID) {
        guard let profile = accountStore.profiles.first(where: { $0.id == id }) else { return }
        switch RegistrationPolicy.decide(.setRegister(id, on: on), in: switchState) {
        case .refuse(.callInProgress):
            show(toast: .accountEditorRegisterBusy, symbol: "phone.fill")
        case .refuse(.ephemeralCLISession), .refuse(.duplicateAccount):
            return
        case .apply:
            if on, accountStore.isDuplicateOfEarlier(id: id) {
                show(toast: .accountDuplicateRefused, symbol: "exclamationmark.triangle.fill")
                return
            }
            accountStore.setRegister(on, id: id)
            if on { switchOn(profile) } else { switchOff(profileID: id) }
        }
    }

    /// What the account of a profile is doing with its registration now.
    func registration(for id: UUID) -> RegistrationState {
        if let session = sessions.first(where: { $0.profileID == id }) { return session.status.registration }
        if let profile = accountStore.profiles.first(where: { $0.id == id }),
            opening.contains(accountKey(user: profile.user, domain: profile.domain))
        {
            return .registering
        }
        return .idle
    }

    @discardableResult
    func saveProfile(_ draft: AccountDraft) -> Result<AccountProfile, AccountSaveError> {
        let followUp: PhoneFollowUp
        switch RegistrationPolicy.decide(.save(draft.id), in: switchState) {
        case .refuse(let reason):
            return .failure(.refused(reason))
        case .apply(let decision):
            followUp = decision
        }
        let wasInForm = draft.id.flatMap { id in accountStore.profiles.first { $0.id == id } }
            .map { $0.user == user && $0.domain == server } ?? false
        do {
            let saved = try accountStore.save(draft)
            if wasInForm {
                let effectivePassword = (draft.id == saved.id && draft.password.isEmpty) ? password : draft.password
                applyProfileFields(saved, password: effectivePassword)
            }
            if followUp == .reregister {
                // The account registers again with what was saved.
                switchOff(profileID: saved.id)
                if saved.register { switchOn(saved) }
            }
            return .success(saved)
        } catch let failure as AccountValidationFailure {
            return .failure(.invalid(failure.errors))
        } catch AccountStoreError.duplicateAccount {
            show(toast: .accountDuplicateRefused, symbol: "exclamationmark.triangle.fill")
            return .failure(.refused(.duplicateAccount))
        } catch {
            log("account save failed: \(error)", kind: .warning)
            return .failure(.storage)
        }
    }

    func deleteProfile(id: UUID) {
        guard case .apply(let followUp) = RegistrationPolicy.decide(.delete(id), in: switchState) else { return }
        if followUp == .unregister { switchOff(profileID: id) }
        let profile = accountStore.profiles.first { $0.id == id }
        let wasInForm = profile.map { $0.user == user && $0.domain == server } ?? false
        do {
            try accountStore.delete(id: id)
        } catch {
            log("account delete failed: \(error)", kind: .warning)
            return
        }
        if let profile { dialFromKey = DialFrom.afterDeleting(profile, chosen: dialFromKey) }
        if wasInForm {
            if let next = formProfile {
                applyProfileFields(next, password: "")
                _ = loadSavedPassword(for: next.id)
            } else {
                clearAccountFields()
            }
        }
    }

    /// Saves the sign-in form into the profile of its user and server (a new one if none), switched on; nil when nothing is saved (saved
    /// profiles with `--synthetic` keep what they were) or the form does not validate.
    private func persistSignInFormToStore() -> AccountProfile? {
        if !isEphemeralCLISession, options.synthetic { return nil }
        let existing = profileInForm()
        let draft = AccountDraft(
            id: existing?.id,
            label: existing?.label ?? "",
            user: user,
            password: password,
            domain: server,
            portText: portText,
            transport: tcp ? .tcp : .udp,
            outboundProxyText: outboundProxy,
            register: true
        )
        do {
            return try accountStore.save(draft)
        } catch {
            log("account persist failed: \(error)", kind: .warning)
            return nil
        }
    }

    var canRegister: Bool { !user.isEmpty && !server.isEmpty && (UInt16(portText) ?? 0) >= 1 && !isLoadingPassword }
    var isRegistered: Bool { sessions.contains { $0.isRegistered } }
    var isRegistering: Bool {
        !isRegistered && (!opening.isEmpty || sessions.contains { $0.status.registration == .registering })
    }

    // MARK: Log

    func log(_ text: String, kind: LogKind = .info) {
        let now = Date()
        logEntries.append(LogEntry(id: nextLogId, date: now, kind: kind, text: text))
        nextLogId += 1
        if logEntries.count > 500 { logEntries.removeFirst(logEntries.count - 500) }
        logHandle?.write(Data(("\(Self.time(now)) \(text)\n").utf8))
    }

    /// The log as text, one line per event, for the pasteboard.
    var logText: String {
        logEntries.map { "\(Self.time($0.date)) \($0.text)" }.joined(separator: "\n")
    }

    func clearLog() { logEntries = [] }

    /// 24-hour local time of a log line or a registration (`LogTime`).
    static func time(_ date: Date) -> String { LogTime.string(date) }

    func show(toast key: L10n, symbol: String, args: [String] = []) {
        nextToastId += 1
        let id = nextToastId
        toast = Toast(id: id, symbol: symbol, key: key, args: args)
        toastTask?.cancel()
        toastTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(4))
            guard !Task.isCancelled, let self, self.toast?.id == id else { return }
            self.toast = nil
        }
    }

    /// The window, for a script that captures it: `screencapture -l` by its number, or `screenshot`.
    func noteWindow(_ window: NSWindow) {
        self.window = window
        logRaw("DEMO_WINDOW id=\(window.windowNumber)")
    }

    private func logRaw(_ text: String) {
        logHandle?.write(Data((text + "\n").utf8))
    }

    // MARK: Registration

    /// Registers the sign-in form's account, saved into its profile and switched on.
    func register() {
        guard canRegister, let port = UInt16(portText) else { return }
        let trimmedProxy = outboundProxy.trimmingCharacters(in: .whitespacesAndNewlines)
        let account = Phone.Account(
            user: user.trimmingCharacters(in: .whitespacesAndNewlines),
            password: password,
            domain: server.trimmingCharacters(in: .whitespacesAndNewlines),
            port: port,
            transport: tcp ? .tcp : .udp,
            outboundProxy: trimmedProxy.isEmpty ? nil : trimmedProxy
        )
        let key = accountKey(user: account.user, domain: account.domain)
        if let session = sessions.first(where: { $0.key == key }) {
            // An account that registers or is registered stays; one that failed starts again.
            if case .failed = session.status.registration, !session.hasCall { close(session) } else { return }
        }
        let saved = persistSignInFormToStore()
        open(account, profileID: saved?.id, label: saved?.displayName ?? account.user)
    }

    /// Switches every account off (as the one phone was stopped before); one with a call stays, and says so.
    func unregister() {
        // A profile still opening has no session to close: its switch goes off here.
        if !isEphemeralCLISession {
            for profile in accountStore.switchedOn
            where opening.contains(accountKey(user: profile.user, domain: profile.domain))
                && !sessions.contains(where: { $0.profileID == profile.id })
            {
                accountStore.setRegister(false, id: profile.id)
            }
        }
        opening = []
        for session in sessions {
            if session.hasCall {
                show(toast: .accountEditorRegisterBusy, symbol: "phone.fill")
                continue
            }
            if let id = session.profileID, !isEphemeralCLISession { accountStore.setRegister(false, id: id) }
            close(session)
        }
        retireAccountsIfUnused()
    }

    /// Reads the profile's password, then makes its phone.
    private func switchOn(_ profile: AccountProfile) {
        let key = accountKey(user: profile.user, domain: profile.domain)
        guard !opening.contains(key), !sessions.contains(where: { $0.key == key }) else { return }
        opening.insert(key)
        Task { [weak self] in
            guard let self else { return }
            let password = await self.loadPassword(for: profile.id)
            guard self.opening.contains(key) else {
                self.retireAccountsIfUnused()
                return
            }
            self.open(profile.makePhoneAccount(password: password), profileID: profile.id, label: profile.displayName)
        }
    }

    private func switchOff(profileID id: UUID) {
        if let profile = accountStore.profiles.first(where: { $0.id == id }) {
            opening.remove(accountKey(user: profile.user, domain: profile.domain))
        }
        for session in sessions where session.profileID == id { close(session) }
        retireAccountsIfUnused()
    }

    /// Makes the phone of `account` in the one `Accounts` (made now if there is none), and follows it.
    private func open(_ account: Phone.Account, profileID: UUID?, label: String) {
        let key = accountKey(user: account.user, domain: account.domain)
        opening.insert(key)
        Task { [weak self] in
            guard let self else { return }
            // The previous `Accounts` stops first, and a phone of the same account leaves first.
            if let stopping = self.accountsStopping { await stopping.value }
            if let removal = self.removals[key] { await removal.value }
            guard self.opening.remove(key) != nil, !self.shuttingDown,
                !self.sessions.contains(where: { $0.key == key })
            else {
                self.retireAccountsIfUnused()
                return
            }
            self.makeSession(account, profileID: profileID, label: label)
        }
    }

    private func makeSession(_ account: Phone.Account, profileID: UUID?, label: String) {
        let key = accountKey(user: account.user, domain: account.domain)
        do {
            let accounts = try self.accounts ?? makeAccounts()
            let phone = try accounts.add(account)
            // The switches may have been set while there was no phone to tell.
            phone.isMuted = isMuted
            phone.isCameraEnabled = isCameraEnabled
            let session = AccountSession(profileID: profileID, label: label, account: account, phone: phone)
            session.onEvent = { [weak self] event, session in self?.handle(event, from: session) }
            session.onChange = { [weak self] _ in self?.refreshBoard() }
            sessions.append(session)
            log("registering \(key):\(account.port) over \(account.transport == .tcp ? "TCP" : "UDP")")
            logAccount(session)
            session.start()
        } catch {
            fallbackStatus.registration = .failed("could not start the phone")
            log("could not start the phone of \(key): \(error)", kind: .error)
            show(toast: .toastCouldNotStartPhone, symbol: "exclamationmark.triangle.fill")
            retireAccountsIfUnused()
        }
    }

    private func makeAccounts() throws(PhoneError) -> Accounts {
        let synthetic = useSyntheticSource
        let made = try Accounts(media: synthetic ? .synthetic : .automatic, microphoneToneHz: synthetic ? 440 : 0)
        let counters = self.counters
        made.onAudio = { counters.addAudio($0) }
        phoneIsSynthetic = synthetic
        accounts = made
        return made
    }

    /// Stops following the account and takes its phone out of `accounts`; the last one out stops `accounts`.
    private func close(_ session: AccountSession) {
        guard sessions.contains(where: { $0 === session }) else { return }
        session.end()
        sessions.removeAll { $0 === session }
        mergeRecords(of: session)
        fallbackStatus = PhoneStatus()
        if session.loggedRegistered == true { logRaw("DEMO_ACCOUNT user=\(session.account.user) registered=0") }
        log("unregistering \(session.key)")
        refreshBoard()
        let key = session.key
        let accounts = self.accounts
        let removal = Task { [weak self] in
            await accounts?.remove(session.account)
            guard let self else { return }
            self.removals[key] = nil
            self.retireAccountsIfUnused()
        }
        removals[key] = removal
    }

    /// Stops `accounts` when no account uses it or is about to.
    private func retireAccountsIfUnused() {
        guard let accounts, sessions.isEmpty, opening.isEmpty, removals.isEmpty else { return }
        self.accounts = nil
        endMedia()
        let previous = accountsStopping
        accountsStopping = Task { [weak self] in
            await previous?.value
            if let error = await accounts.stop() { self?.log("the accounts did not stop cleanly: \(error)", kind: .warning) }
        }
    }

    /// Stops every phone for good; waits at most `timeout` seconds. Used when the app quits.
    func shutdown(timeout: Double = 3) async {
        shuttingDown = true
        opening = []
        endMedia()
        for session in sessions { session.end() }
        sessions = []
        let accounts = self.accounts
        self.accounts = nil
        let previous = accountsStopping
        guard accounts != nil || previous != nil else { return }
        // Whichever comes first, the stop or the timeout; a stop that is slow is left behind
        // (a task group would wait for it).
        let (finished, signal) = AsyncStream.makeStream(of: Void.self)
        Task {
            await previous?.value
            _ = await accounts?.stop()
            signal.yield()
        }
        Task {
            try? await Task.sleep(for: .seconds(timeout))
            signal.yield()
        }
        for await _ in finished { break }
    }

    // MARK: Accounts and calls, as the views see them

    private func session(_ key: AccountKey) -> AccountSession? { sessions.first { $0.key == key } }
    private func session(user: String) -> AccountSession? { sessions.first { $0.account.user == user } }

    /// The account the dialer calls from: `dialFromKey`'s, else the first switched-on one, else the first.
    var dialSession: AccountSession? {
        let key = DialFrom.key(chosen: dialFromKey, switchedOn: accountStore.switchedOn, sessions: sessions.map(\.key))
        return sessions.first { $0.key == key }
    }

    /// The account of the call the stage shows.
    private var focusSession: AccountSession? { board.focus.flatMap { session($0.id) } }

    /// The stage's status: the focus call's account, else the dialer's.
    var status: PhoneStatus { (focusSession ?? dialSession)?.status ?? fallbackStatus }
    /// Every account's calls, newest first; `current` is the focus call.
    var history: CallLog { CallLog(records: allCalls.records, current: focusSession?.history.current) }
    var registeredAt: Date? { (focusSession ?? dialSession)?.registeredAt }

    private func mergeRecords(of session: AccountSession) {
        let new = session.history.records.filter { $0.id > session.mergedThrough }
        guard let newest = new.map(\.id).max() else { return }
        allCalls.merge(new)
        session.mergedThrough = newest
    }

    /// Puts each account's call on the board and tells what changed.
    private func refreshBoard() {
        guard !previewing else { return }
        var next = board
        for row in next.rows where !sessions.contains(where: { $0.key == row.id }) { next.set(nil, for: row.id) }
        for session in sessions { next.set(session.row, for: session.key) }
        if next != board { board = next }
        let withCall = sessions.compactMap { s in s.row.map { (s.account.user, $0.mode) } }
        let line = "DEMO_CALLS count=\(withCall.count)" + withCall.map { " \($0.0)=\(Self.name($0.1))" }.joined()
        if line != lastCallsLine {
            lastCallsLine = line
            logRaw(line)
        }
        syncMedia()
    }

    private static func name(_ mode: Accounts.Mode) -> String {
        switch mode {
        case .idle: "idle"
        case .held: "held"
        case .private: "private"
        case .merged: "merged"
        }
    }

    private func logAccount(_ session: AccountSession) {
        let registered = session.isRegistered
        guard session.loggedRegistered != registered else { return }
        session.loggedRegistered = registered
        logRaw("DEMO_ACCOUNT user=\(session.account.user) registered=\(registered ? 1 : 0)")
    }

    // MARK: Commands

    /// Calls `dialTarget` from the dialer's account.
    func call(video: Bool) {
        guard let session = dialSession else { return }
        startCall(from: session, to: dialTarget, video: video)
    }

    private func startCall(from session: AccountSession, to target: String, video: Bool) {
        let target = target.trimmingCharacters(in: .whitespaces)
        let key = session.key
        guard session.isRegistered, !target.isEmpty, session.status.call == .idle, !startingCalls.contains(key)
        else { return }
        startingCalls.insert(key)
        Task {
            await checkAccess(video: video)
            startingCalls.remove(key)
            // The permission prompt may have stayed open while the phone stopped or a call arrived.
            guard sessions.contains(where: { $0 === session }), session.status.call == .idle, let accounts else { return }
            do throws(PhoneError) {
                session.follow(try accounts.startCall(from: session.account, to: target, video: video))
            } catch {
                log("could not call \(target) from \(key): \(error)", kind: .error)
            }
        }
    }

    /// The first ringing call.
    private var ringingKey: AccountKey? { board.rows.first { $0.phase == .incoming }?.id }

    func answer(video: Bool) {
        if let key = ringingKey { answer(key, video: video) }
    }

    func answer(_ key: AccountKey, video: Bool) {
        guard let session = session(key), case .incoming = session.status.call, !startingCalls.contains(key) else {
            return
        }
        startingCalls.insert(key)
        stopRingingIfNoneRings(answering: key)
        Task {
            await checkAccess(video: video)
            startingCalls.remove(key)
            // The caller may have given up while the permission prompt was open.
            guard sessions.contains(where: { $0 === session }), case .incoming = session.status.call,
                let call = session.phone.incomingCall
            else { return }
            do throws(PhoneError) { try call.answer(video: video) } catch {
                log("could not answer on \(key): \(error)", kind: .error)
            }
        }
    }

    func reject() {
        if let key = ringingKey { reject(key) }
    }

    func reject(_ key: AccountKey) {
        guard let session = session(key), case .incoming = session.status.call, let call = session.phone.incomingCall
        else { return }
        do throws(PhoneError) { try call.decline() } catch {
            log("could not decline on \(key): \(error)", kind: .error)
            return
        }
        session.declined()
        mergeRecords(of: session)
        log("call declined on \(key)", kind: .call)
        refreshBoard()
        stopRingingIfNoneRings()
    }

    func hangUp() {
        if let key = board.focus?.id { hangUp(key) }
    }

    func hangUp(_ key: AccountKey) {
        guard let session = session(key) else { return }
        session.hangUpRequested()
        guard let call = session.currentCall else { return }
        do throws(PhoneError) { try call.hangUp() } catch { log("could not hang up on \(key): \(error)", kind: .error) }
    }

    /// Holds the focus call, or gives a held one the focus back.
    func toggleHold() {
        guard let row = board.focus, row.phase == .active else { return }
        if isHeld { resume(row.id) } else { hold(row.id) }
    }

    func hold(_ key: AccountKey) {
        guard let call = activeCall(of: key) else { return }
        do throws(PhoneError) { try accounts?.hold(call) } catch {
            log("hold refused on \(key): \(error)", kind: .error)
            show(toast: .toastHoldRefused, symbol: "exclamationmark.triangle.fill", args: ["\(error)"])
        }
    }

    /// Gives the call the focus: it is heard and spoken to, the others are held.
    func resume(_ key: AccountKey) {
        guard let call = activeCall(of: key) else { return }
        do throws(PhoneError) { try accounts?.focus(call) } catch {
            log("resume refused on \(key): \(error)", kind: .error)
            show(toast: .toastHoldRefused, symbol: "exclamationmark.triangle.fill", args: ["\(error)"])
        }
    }

    /// Joins every active call into one conference.
    func merge() {
        let calls = board.mergeable.compactMap { activeCall(of: $0) }
        guard calls.count >= 2 else { return }
        do throws(PhoneError) { try accounts?.merge(calls) } catch {
            log("merge refused: \(error)", kind: .error)
            show(toast: .callsMergeFailed, symbol: "exclamationmark.triangle.fill", args: ["\(error)"])
        }
    }

    /// Takes the call out of the conference: it alone is heard and spoken to.
    func split(_ key: AccountKey) {
        guard let call = activeCall(of: key) else { return }
        do throws(PhoneError) { try accounts?.split(call) } catch {
            log("split refused on \(key): \(error)", kind: .error)
            show(toast: .callsSplitFailed, symbol: "exclamationmark.triangle.fill", args: ["\(error)"])
        }
    }

    private func activeCall(of key: AccountKey) -> Call? {
        guard let call = session(key)?.phone.activeCall, call.state == .active else { return nil }
        return call
    }

    func sendDigit(_ d: String) {
        guard let row = board.focus, row.phase == .active, let call = activeCall(of: row.id),
            (try? call.sendDTMF(d)) != nil
        else { return }
        sentDigits += d
        log("sent the tone \(d)", kind: .call)
    }

    /// Calls the far end of an earlier call again.
    func redial(_ record: CallRecord) {
        let peer = Peer(record.peer)
        dialTarget = record.direction == .outgoing ? record.peer : (peer.address.split(separator: "@").first.map(String.init) ?? peer.address)
        call(video: record.video)
    }

    var isCallActive: Bool { board.focus?.phase == .active }
    var isCallIdle: Bool { board.rows.isEmpty }
    var activeVideo: Bool { if case .active(let v, _, _) = status.call { v } else { false } }
    var isHeld: Bool {
        if board.focus?.mode == .held { return true }
        if case .active(_, let h, _) = status.call { return h }
        return false
    }
    var isRemoteHeld: Bool { if case .active(_, _, let h) = status.call { h } else { false } }
    var isRingingOut: Bool {
        switch board.focus?.phase { case .dialing, .ringingOut: true; default: false }
    }
    var canCall: Bool {
        guard let session = dialSession else { return false }
        return session.isRegistered && session.status.call == .idle && !startingCalls.contains(session.key)
            && !dialTarget.trimmingCharacters(in: .whitespaces).isEmpty
    }
    /// The far end of the focus call.
    var peer: Peer? { history.current.map { Peer($0.peer) } }
    /// The phone of the focus call, else the dialer's, for the camera preview.
    var livePhone: Phone? { (focusSession ?? dialSession)?.phone }
    /// The media source is the accounts': it is changed before they are made.
    var canChangeSource: Bool { accounts == nil && sessions.isEmpty && opening.isEmpty }
    /// Before a call starts, asks for the camera and microphone the phone is going to use, so the prompt does not come
    /// mid-call; a refusal is told, and the call goes on without that device.
    private func checkAccess(video: Bool) async {
        callIsSynthetic = phoneIsSynthetic
        callUsesTone = phoneIsSynthetic
        guard !phoneIsSynthetic else { return }
        if !(await Self.access(.audio)) {
            log("microphone access denied: sending silence for this call", kind: .warning)
            show(toast: .toastNoMicAccess, symbol: "mic.slash.fill")
        }
        if video, !(await Self.access(.video)) {
            log("camera access denied: sending no picture for this call", kind: .warning)
            show(toast: .toastNoCameraAccess, symbol: "video.slash.fill")
        }
    }

    private static func access(_ type: AVMediaType) async -> Bool {
        switch AVCaptureDevice.authorizationStatus(for: type) {
        case .authorized: return true
        case .notDetermined: return await AVCaptureDevice.requestAccess(for: type)
        default: return false
        }
    }

    // MARK: Events

    private func handle(_ event: PhoneEvent, from session: AccountSession) {
        log("\(session.account.user): \(event.logLine)", kind: event.logKind)
        mergeRecords(of: session)
        switch event {
        case .registered:
            logAccount(session)
            if let target = options.autoCall, !autoCallDone, session === dialSession {
                autoCallDone = true
                dialTarget = target
                Task { [weak self] in
                    try? await Task.sleep(for: .seconds(2))
                    guard let self, self.sessions.contains(where: { $0 === session }) else { return }
                    self.startCall(from: session, to: target, video: true)
                }
            }
        case .registrationFailed, .registrationLost:
            logAccount(session)
        case .incoming:
            if options.autoAnswer { answer(session.key, video: true) } else { startRinging() }
        case .answered:
            lastReport = nil
        case .holdFailed(let code):
            show(toast: .toastRemoteHoldRefused, symbol: "exclamationmark.triangle.fill", args: ["\(code)"])
        case .ended(_, let report):
            lastReport = report
        case .cancelled:
            show(toast: .toastMissedCall, symbol: "phone.arrow.down.left")
        case .stopped:
            close(session)
        default:
            break
        }
        stopRingingIfNoneRings()
    }

    private func stopRingingIfNoneRings(answering key: AccountKey? = nil) {
        let rings = sessions.contains { session in
            guard session.key != key, case .incoming = session.status.call else { return false }
            return true
        }
        if !rings { stopRinging() }
    }

    // MARK: Script

    /// Takes the steps of `--script`, each as its button would.
    private func run(_ steps: [ScriptStep]) async {
        for step in steps {
            switch step {
            case .wait(let seconds): try? await Task.sleep(for: .seconds(seconds))
            case .call(let target, let video):
                dialTarget = target
                call(video: video)
            case .answer(let video): answer(video: video)
            case .decline: reject()
            case .hold: if !isHeld { toggleHold() }
            case .resume: if isHeld { toggleHold() }
            case .mute(let on): isMuted = on
            case .camera(let on): isCameraEnabled = on
            case .digits(let digits): for d in digits { sendDigit(String(d)) }
            case .hangUp: hangUp()
            case .callFrom(let user, let target, let video):
                if let session = scriptSession(user) { startCall(from: session, to: target, video: video) }
            case .answerAccount(let user): if let session = scriptSession(user) { answer(session.key, video: true) }
            case .holdAccount(let user): if let session = scriptSession(user) { hold(session.key) }
            case .resumeAccount(let user): if let session = scriptSession(user) { resume(session.key) }
            case .hangUpAccount(let user): if let session = scriptSession(user) { hangUp(session.key) }
            case .merge: merge()
            case .split(let user): if let session = scriptSession(user) { split(session.key) }
            case .waitCalls(let count): await waitForCalls(count)
            case .screenshot: writeWindowPNG()
            }
        }
    }

    private func scriptSession(_ user: String) -> AccountSession? {
        if let session = session(user: user) { return session }
        log("script: no account \(user)", kind: .warning)
        return nil
    }

    private var activeCallCount: Int { board.rows.filter { $0.phase == .active }.count }

    /// Waits up to 30 s until `count` accounts have an active call: a call that still rings cannot be merged.
    private func waitForCalls(_ count: Int) async {
        let deadline = Date().addingTimeInterval(30)
        while activeCallCount < count {
            guard Date() < deadline else {
                log("script: \(count) calls not reached in 30 s (\(activeCallCount) active)", kind: .warning)
                return
            }
            try? await Task.sleep(for: .milliseconds(100))
        }
    }

    /// The window as it is drawn now, to `--window-png`; needs no Screen Recording permission.
    private func writeWindowPNG() {
        guard let path = options.windowPNG else {
            log("script: screenshot needs --window-png", kind: .warning)
            return
        }
        guard let view = window?.contentView, let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) else {
            log("script: no window to capture", kind: .warning)
            return
        }
        view.cacheDisplay(in: view.bounds, to: rep)
        guard let data = rep.representation(using: .png, properties: [:]) else { return }
        do {
            try data.write(to: URL(fileURLWithPath: path), options: .atomic)
            log("window written to \(path)")
        } catch {
            log("could not write \(path): \(error)", kind: .warning)
        }
    }

    // MARK: Ringing

    /// Rings and asks for attention until the call is answered, declined or gone.
    private func startRinging() {
        attentionRequest = NSApp.requestUserAttention(.criticalRequest)
        guard !options.silent else { return }
        ringTask?.cancel()
        ringTask = Task {
            while !Task.isCancelled {
                NSSound(named: "Glass")?.play()
                try? await Task.sleep(for: .seconds(2))
            }
        }
    }

    private func stopRinging() {
        if let request = attentionRequest { NSApp.cancelUserAttentionRequest(request) }
        attentionRequest = nil
        ringTask?.cancel()
        ringTask = nil
    }

    // MARK: Media

    /// Shows the pictures and stats of the focus call while it is active.
    private func syncMedia() {
        // Each active call has pictures of its own; the grid of tiles draws them itself.
        var active: [AccountKey: Call] = [:]
        for row in board.rows where row.phase == .active {
            if let call = activeCall(of: row.id) { active[row.id] = call }
        }
        for (key, entry) in media where active[key] !== entry.call {
            entry.stop()
            media[key] = nil
        }
        for (key, call) in active where media[key] == nil { media[key] = CallMedia(key: key, call: call) }
        if !previewing { for entry in media.values { entry.wantsPictures = showsTiles } }
        let focus = focusSession?.phone.activeCall.flatMap { $0.state == .active ? $0 : nil }
        guard focus !== mediaCall else { return }
        if let focus { startMedia(focus) } else { endMedia() }
    }

    private func startMedia(_ call: Call) {
        endMedia()
        mediaCall = call
        counters.reset()
        stats = nil
        statsHistory.reset()
        sentDigits = ""
        if !call.hasVideo { callIsSynthetic = false }
        tickTask = Task { [weak self] in
            var n = 0
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(100))
                guard let self, !Task.isCancelled else { return }
                n += 1
                var level = max(self.counters.takeLevel(), self.remoteLevel * 0.75)
                if level < 0.02 { level = 0 }
                if level == 0 ? self.remoteLevel != 0 : abs(level - self.remoteLevel) > 0.01 { self.remoteLevel = level }
                if n % 10 == 0 { await self.secondTick(call) }
            }
        }
    }

    private func secondTick(_ call: Call) async {
        let fetched = await call.stats()
        guard mediaCall === call, case .active = status.call else { return }
        stats = fetched
        if let fetched { statsHistory.append(StatsSample(fetched)) }
        let pictures = media.values.first { $0.call === call }?.counters.totals
        let t = (video: pictures?.video ?? 0, audio: counters.totals.audio, newest: pictures?.newest)
        logRaw("DEMO_CALL decoded=\(t.video) audio_frames=\(t.audio)")
        // With a tile for each call: the pictures each has decoded.
        if showsTiles {
            for row in tileRows {
                guard let entry = media[row.id] else { continue }
                let user = row.id.split(separator: "@").first.map(String.init) ?? row.id
                logRaw("DEMO_TILE user=\(user) peer=\(row.peer) decoded=\(entry.counters.totals.video) mode=\(Self.name(row.mode))")
            }
        }
        if let path = options.snapshotFile, let picture = t.newest {
            await Task.detached { Self.writeSnapshot(picture, to: path) }.value
        }
    }

    nonisolated private static func writeSnapshot(_ picture: CVPixelBuffer, to path: String) {
        let image = CIImage(cvPixelBuffer: picture)
        let context = CIContext()
        guard let data = context.pngRepresentation(
            of: image, format: .RGBA8, colorSpace: CGColorSpace(name: CGColorSpace.sRGB)!)
        else { return }
        try? data.write(to: URL(fileURLWithPath: path), options: .atomic)
    }

    private func endMedia() {
        mediaCall = nil
        tickTask?.cancel()
        tickTask = nil
        remoteLevel = 0
        stats = nil
    }
}
