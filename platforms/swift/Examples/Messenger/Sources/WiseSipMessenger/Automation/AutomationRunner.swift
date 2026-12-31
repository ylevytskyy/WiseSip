import Foundation
import MessengerKit
#if os(macOS)
import AppKit
#endif
import SwiftData
import WiseSip

/// Drives the app by itself from the launch options (the live gate's and the screenshots'): starts the account, then
/// takes the `--script` steps and prints the `MESSENGER` lines the gate judges. Debug builds only: `LaunchOptions.parse`
/// is nil in a Release build, so nothing here runs there. A line never carries a text, a password, a key or a state
/// blob; a text is shown as its length and the first 12 hex digits of its SHA-256 (`AutomationLine`).
@MainActor final class AutomationRunner {
    private let model: AppModel
    private let options: LaunchOptions
    private let route: ScreenRoute
    private var user: String?
    private var video: [CallHandleID: Bool] = [:]
    private var pollers: [CallHandleID: Task<Void, Never>] = [:]
    private var counters: [CallHandleID: FrameCount] = [:]
    /// The incoming call screen (the SDK's IncomingCallView) has appeared and no answer has used it yet.
    private var incomingScreenShown = false

    init(model: AppModel, options: LaunchOptions, route: ScreenRoute) {
        self.model = model
        self.options = options
        self.route = route
        model.eventObserver = { [weak self] event in self?.observe(event) }
        model.screenObserver = { [weak self] name in
            self?.emit(AutomationLine.screen(name))
            if name == "incoming-call" { self?.incomingScreenShown = true }
        }
    }

    // MARK: Output

    /// One line to standard output, written at once (the gate reads the file while the app runs).
    private func emit(_ line: String) {
        FileHandle.standardOutput.write(Data((line + "\n").utf8))
    }

    private func fail(_ what: String, _ error: Error) {
        // A Keychain error carries a status code only; any other error is named by its type (never its text).
        let detail = (error as? SecretsError).map { " " + String(describing: $0) } ?? ""
        emit("MESSENGER error \(what) \(String(describing: type(of: error)))\(detail)")
    }

    // MARK: Events (called after the services handled them)

    private func observe(_ event: AppEvent) {
        switch event {
        case let .registration(user, state):
            if state == .registered { emit(AutomationLine.registered(user: user)) }
        case let .received(_, from, text, encrypted):
            emit(AutomationLine.received(from: from, encrypted: encrypted, text: text))
        case let .delivered(_, id):
            emit(AutomationLine.delivered(id: id))
        case let .keyChanged(user, peer, _):
            emit(AutomationLine.keyChanged(peer: peer))
            // The banners the conversation shows for the peer (the view draws the same list): one while the change awaits a decision.
            let shown = Conversation.banners(for: model.chat.trust(user: user, peer: peer)).count
            if case .keyChanged = model.chat.trust(user: user, peer: peer) {
                emit(AutomationLine.banner(peer: peer, count: shown))
            }
        case let .incoming(_, id):
            video[id] = model.calls.call(for: id)?.hasVideo ?? false
            emit(AutomationLine.call(phase: "incoming", video: video[id] ?? false))
        case let .callChanged(_, id, phase):
            if let hasVideo = model.calls.call(for: id)?.hasVideo { video[id] = hasVideo }
            let withVideo = video[id] ?? false
            switch phase {
            case .ringing: emit(AutomationLine.call(phase: "ringing", video: withVideo))
            case .connecting: emit(AutomationLine.call(phase: "connecting", video: withVideo))
            case .active:
                emit(AutomationLine.call(phase: "active", video: withVideo))
                pollPictures(of: id)
            case .ended:
                emit(AutomationLine.call(phase: "ended", video: withVideo))
                pollers[id]?.cancel()
                pollers[id] = nil
                counters[id] = nil
                video[id] = nil
            }
        case .trusted, .undecryptable:
            break
        }
    }

    /// While the call is active: counts the pictures it delivers (`Call.videoFrames`, as the demo counts them) and
    /// prints the count once a second.
    private func pollPictures(of id: CallHandleID) {
        guard pollers[id] == nil, let call = model.calls.call(for: id) else { return }
        let counter = FrameCount()
        counters[id] = counter
        let counting = Task { @MainActor in
            // A picture counts when it can be made into a pixel buffer, as the demo counts them.
            for await frame in call.videoFrames where frame.makePixelBuffer() != nil { counter.add() }
        }
        pollers[id] = Task { @MainActor [weak self] in
            defer { counting.cancel() }
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(1))
                guard !Task.isCancelled, let self else { return }
                self.emit(AutomationLine.videoDecoded(counter.value))
                if let stats = await call.stats() {
                    self.emit("MESSENGER audio stats rtp-sent=\(stats.audioRtpSent) rtp-received=\(stats.audioRtpReceived)")
                    self.emit("MESSENGER video stats rtp-sent=\(stats.videoRtpSent) rtp-received=\(stats.videoRtpReceived) "
                        + "encoded=\(stats.videoFramesEncoded) core-decoded=\(stats.videoFramesDecoded)")
                }
            }
        }
    }

    // MARK: Run

    /// Starts what the app would start at launch, adds the account the options name, waits until it is registered, then
    /// takes the script's steps.
    func run() async {
        emit(AutomationLine.started(user: options.account?.user))
        // The ended call waits for its picture (`shoot` closes it): a slow capture must not meet the next screen.
        if options.shotsDir != nil { model.callCenter.endedHold = 60 }
        model.accounts.mediaEncryption = options.mediaEncryption ?? .off
        model.accounts.keyExchange = options.keyExchange ?? .sdes
        model.accounts.ice = options.ice ?? .off
        model.accounts.iceServers = options.iceServers
        model.accounts.followsNetworkChanges = options.followNetwork
        await model.accounts.restoreAtLaunch()
        if let account = options.account {
            user = account.user
            do { try await addAccount(account) } catch { fail("account", error) }
        } else {
            user = (try? model.context.fetch(FetchDescriptor<AccountProfile>()))?.first?.user
        }
        guard let user else { return await finish() }
        if options.seed {
            do { try DemoSeed.apply(to: model.context, user: user, now: Date()) } catch { fail("seed", error) }
        }
        guard await until(timeout: 30, { self.model.accounts.status(of: user) == .registered }) else {
            emit("MESSENGER error register-timeout")
            return await finish()
        }
        for step in options.script {
            if case .quit = step { break }
            await take(step, as: user)
        }
        await finish()
    }

    /// A script with a `quit` step stops the accounts (they unregister) and exits; without one the app stays up.
    private func finish() async {
        guard options.script.contains(.quit) else { return }
        await model.stop()
        exit(0)
    }

    private func addAccount(_ account: LaunchOptions.Account) async throws {
        let profiles = (try? model.context.fetch(FetchDescriptor<AccountProfile>())) ?? []
        let profile = profiles.first { $0.user == account.user } ?? AccountService.newProfile(user: account.user, domain: account.host)
        profile.domain = account.host
        profile.port = account.port
        profile.transportRaw = (options.transport ?? .tls).rawValue
        if let ca = options.caFile {
            let source = URL(fileURLWithPath: ca)
            let copy = model.dataDirectory.appendingPathComponent(source.lastPathComponent)
            if !FileManager.default.fileExists(atPath: copy.path) { try FileManager.default.copyItem(at: source, to: copy) }
            profile.caFileName = source.lastPathComponent
        }
        try await model.accounts.save(profile, password: account.password)
    }

    private func take(_ step: ScriptStep, as user: String) async {
        switch step {
        case let .wait(seconds):
            try? await Task.sleep(for: .seconds(seconds))
        case let .text(peer, text):
            await model.chat.send(text, to: peer, from: user)
            let chats = (try? model.context.fetch(FetchDescriptor<Chat>())) ?? []
            let sent = chats.first { $0.accountUser == user && $0.peer == peer }?.messages
                .last { $0.outgoing && !$0.isSystem && $0.text == text }
            if let sent, sent.state != .failed, let id = sent.coreID {
                emit(AutomationLine.sent(id: id, text: text))
            } else {
                emit(AutomationLine.sendFailed(reason: sent?.failureReason ?? "unknown"))
            }
        case let .call(peer, withVideo):
            do { try await model.callCenter.call(peer, from: user, video: withVideo) } catch { fail("call", error) }
        case .answer:
            // Answers once the incoming call screen is up, as a person would (the gate wants its line before "call active").
            guard await until(timeout: 30, { self.model.callCenter.ringing != nil && self.incomingScreenShown }),
                  let id = model.callCenter.ringing else {
                return emit("MESSENGER error no-incoming-call")
            }
            incomingScreenShown = false
            do { try model.callCenter.answer(id, video: true) } catch { fail("answer", error) }
        case .hangUp:
            do { try model.callCenter.hangUpShown() } catch { fail("hang-up", error) }
        case let .acceptKey(peer):
            do { try await model.chat.acceptKeyChange(user: user, peer: peer) } catch { fail("accept-key", error) }
        case .open, .screen:
            if case .screen(.contact) = step {
                // The safety number is there once an encrypted message has come or gone.
                guard await until(timeout: 30, { self.hasSafetyNumber(for: self.route.chat) }) else {
                    return emit("MESSENGER error safety-number-timeout")
                }
            }
            if !route.apply(step, user: user) { emit("MESSENGER error screen-not-available") }
        case let .screenshot(name):
            await shoot(name)
        case .quit:
            break
        }
    }

    private func hasSafetyNumber(for target: ChatTarget?) -> Bool {
        guard let target else { return false }
        switch model.chat.trust(user: target.user, peer: target.peer) {
        case .trusted, .keyChanged: return true
        case .unknown: return false
        }
    }

    /// A screenshot step: waits for the screen the name stands for (the call screens come with a real call), then
    /// announces `MESSENGER shot <name> window=<n>` and holds the screen until the gate acknowledges (`<name>.ack` in
    /// `--shots-dir`). `window` is the macOS window number to capture (0 on iOS: the gate takes the simulator's screen).
    private func shoot(_ name: String) async {
        switch name {
        case "incoming-call":
            guard await until(timeout: 30, { self.model.callCenter.ringing != nil && self.incomingScreenShown }) else {
                return emit("MESSENGER error shot-\(name)")
            }
            try? await Task.sleep(for: .seconds(1))
        case "active-call":
            // The test pattern must be on the screen: pictures have been decoded for a while.
            guard await until(timeout: 40, {
                guard let id = self.model.callCenter.active, let counter = self.counters[id] else { return false }
                return counter.value >= 30
            }) else { return emit("MESSENGER error shot-\(name)") }
            try? await Task.sleep(for: .seconds(1))
        case "ended-call":
            guard await until(timeout: 10, { self.model.callCenter.ended != nil }) else { return emit("MESSENGER error shot-\(name)") }
            try? await Task.sleep(for: .seconds(1))
        default:
            // Let the screen settle after the step that brought it up.
            try? await Task.sleep(for: .seconds(1))
        }
        var window = 0
        #if os(macOS)
        // The call window while a call is shown (the system captures it with its video layer), else the main window.
        if let call = WindowCapture.callWindow, model.callCenter.shown != nil {
            WindowCapture.showOnEverySpace(call)
            window = call.windowNumber
        } else if let main = WindowCapture.sizedMainWindow() {
            WindowCapture.showOnEverySpace(main)
            window = main.windowNumber
        }
        if window == 0 {
            let windows = NSApp.windows.map { "\($0.title.isEmpty ? "-" : $0.title):v\($0.isVisible ? 1 : 0):m\($0.canBecomeMain ? 1 : 0)" }
            return emit("MESSENGER error shot-\(name) windows=\(windows.joined(separator: ","))")
        }
        #endif
        emit("MESSENGER shot \(name) window=\(window)")
        // The screen stays as it is until the gate has taken its picture and says so with `<name>.ack` in --shots-dir: no
        // timing guess, so a slow capture can never land on the next screen. No answer in 30 s fails the run loudly.
        guard let dir = options.shotsDir else { return }
        defer { if name == "ended-call" { model.callCenter.dismissEnded() } }
        let ack = URL(fileURLWithPath: dir, isDirectory: true).appendingPathComponent("\(name).ack")
        guard await until(timeout: 30, { FileManager.default.fileExists(atPath: ack.path) }) else {
            return emit("MESSENGER error shot-ack-timeout \(name)")
        }
    }

    /// Polls `condition` until it holds; false after `timeout` seconds.
    private func until(timeout: Double, _ condition: () -> Bool) async -> Bool {
        let end = Date().addingTimeInterval(timeout)
        while Date() < end {
            if condition() { return true }
            try? await Task.sleep(for: .milliseconds(200))
        }
        return condition()
    }
}

/// The pictures a call has delivered so far (read and written on the main actor).
@MainActor private final class FrameCount {
    private(set) var value: UInt64 = 0
    func add() { value += 1 }
}
