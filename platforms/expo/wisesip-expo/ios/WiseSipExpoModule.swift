import AVFoundation
import ExpoModulesCore

/// One event for JavaScript: the Expo event's name and its (flat or nested) dictionary.
struct Outgoing: @unchecked Sendable {
    let name: String
    let payload: [String: Any]
}

func phoneID(_ account: Phone.Account) -> String { "\(account.user)@\(account.domain)" }

/// The id of a call that is unique across the `Accounts`: Swift call ids are per phone, so it is `<PhoneId>/<core id>`.
func callID(_ phone: String, _ call: Call) -> String { "\(phone)/\(call.id)" }

func registrationOutgoing(_ phone: String, _ registration: Phone.Registration) -> Outgoing {
    var out: [String: Any] = ["phone": phone]
    switch registration {
    case .registering: out["kind"] = "registering"
    case .registered(let expires): out["kind"] = "registered"; out["expires"] = expires
    case .failed(let status, let reason):
        out["kind"] = "failed"; out["reason"] = reason
        if let status { out["status"] = status }
    case .lost(let reason): out["kind"] = "lost"; out["reason"] = reason
    case .stopped: out["kind"] = "stopped"
    }
    return Outgoing(name: "onRegistrationChanged", payload: out)
}

func modeName(_ mode: Accounts.Mode) -> String {
    switch mode {
    case .idle: "idle"
    case .held: "held"
    case .private: "private"
    case .merged: "merged"
    }
}

func endKindName(_ kind: CallEnd.Kind) -> String {
    switch kind {
    case .localHangup: "localHangup"
    case .remoteHangup: "remoteHangup"
    case .declined: "declined"
    case .busy: "busy"
    case .notFound: "notFound"
    case .rejected: "rejected"
    case .noAnswer: "noAnswer"
    case .cancelled: "cancelled"
    case .missed: "missed"
    case .localDeclined: "localDeclined"
    case .network: "network"
    case .media: "media"
    case .invalidTarget: "invalidTarget"
    case .mediaTimeout: "mediaTimeout"
    case .sessionExpired: "sessionExpired"
    case .noAck: "noAck"
    case .registrationLost: "registrationLost"
    case .phoneStopped: "phoneStopped"
    case .unknown: "unknown"
    }
}

/// The snapshot of a call that every call event carries (`CallInfo` of the TypeScript interface).
@MainActor func callInfo(_ phone: String, _ call: Call) -> [String: Any] {
    var out: [String: Any] = [
        "id": callID(phone, call), "account": phone,
        "direction": call.direction == .incoming ? "incoming" : "outgoing",
        "remote": call.remote, "sipCallId": call.sipCallID,
        "hasVideo": call.hasVideo, "isOnHold": call.isOnHold, "isRemoteOnHold": call.isRemoteOnHold,
        "mode": modeName(call.mode),
    ]
    switch call.state {
    case .calling: out["state"] = "calling"
    case .ringing: out["state"] = "ringing"
    case .incoming: out["state"] = "incoming"
    case .active: out["state"] = "active"
    case .ended(let end):
        out["state"] = "ended"
        var e: [String: Any] = ["kind": endKindName(end.kind), "reason": end.reason, "report": end.report]
        if let status = end.sipStatus { e["sipStatus"] = status }
        out["end"] = e
    }
    return out
}

func statsPayload(_ s: CallStats) -> [String: Any] {
    func n(_ v: UInt64) -> Int { Int(clamping: v) }
    return [
        "hasVideo": s.hasVideo, "durationMs": n(s.durationMs), "audioRtpSent": n(s.audioRtpSent),
        "audioRtpReceived": n(s.audioRtpReceived), "audioRtpLost": n(s.audioRtpLost), "videoRtpSent": n(s.videoRtpSent),
        "videoRtpReceived": n(s.videoRtpReceived), "videoFramesEncoded": n(s.videoFramesEncoded),
        "videoFramesDecoded": n(s.videoFramesDecoded), "videoKeyframesSent": n(s.videoKeyframesSent),
        "videoPliSent": n(s.videoPliSent), "videoPliReceived": n(s.videoPliReceived), "videoBytesSent": n(s.videoBytesSent),
    ]
}

/// The id of an end-to-end text, unique across the `Accounts` as a call's: `<PhoneId>/<core id>`.
func messageID(_ phone: String, _ id: MessageID) -> String { "\(phone)/\(id.rawValue)" }

/// The flat `onMessageEvent` of a phone's message event (`NativeMessageEvent` of the TypeScript interface).
func messageOutgoing(_ phone: String, _ event: MessageEvent) -> Outgoing {
    var out: [String: Any] = ["phone": phone]
    switch event {
    case .received(let message):
        out["kind"] = "received"; out["from"] = message.from; out["text"] = message.text ?? ""; out["encrypted"] = message.isEncrypted
    case .delivered(let id):
        out["kind"] = "delivered"; out["id"] = messageID(phone, id)
    case .trusted(let peer, let safetyNumber):
        out["kind"] = "trusted"; out["peer"] = peer; out["safetyNumber"] = safetyNumber
    case .keyChanged(let peer, let safetyNumber):
        out["kind"] = "keyChanged"; out["peer"] = peer; out["safetyNumber"] = safetyNumber
    case .undecryptable(let peer):
        out["kind"] = "undecryptable"; out["peer"] = peer
    }
    return Outgoing(name: "onMessageEvent", payload: out)
}

func transportName(_ transport: Phone.Transport) -> String {
    switch transport {
    case .udp: "udp"
    case .tcp: "tcp"
    case .tls: "tls"
    }
}

struct AccountRecord: Record {
    @Field var user: String = ""
    @Field var password: String = ""
    @Field var domain: String = ""
    @Field var port: Int = 5060
    @Field var transport: String = "udp"
    @Field var outboundProxy: String?
    @Field var caFile: String?

    var account: Phone.Account {
        let mapped: Phone.Transport = switch transport {
        case "tls": .tls
        case "tcp": .tcp
        default: .udp
        }
        return Phone.Account(
            user: user, password: password, domain: domain, port: UInt16(clamping: port),
            transport: mapped, outboundProxy: outboundProxy, caFile: mapped == .tls ? caFile : nil)
    }
}

/// A refusal of the SDK: its code is the `PhoneError` case name, which the TypeScript wrapper turns into a `PhoneException`.
final class PhoneRefused: Exception, @unchecked Sendable {
    init(_ error: PhoneError) {
        super.init(name: "PhoneRefused", description: "The Core refused the command: \(error)", code: "\(error)")
    }
}

/// A send the server refused or that never went (`NativeSendFailure`): `sendText` resolves with it, because only a code and a
/// message of a rejection reach JavaScript. `status` is absent when the server gave none.
func sendFailure(_ failure: MessageFailure) -> [String: Any] {
    var out: [String: Any] = ["reason": failure.reason]
    if let status = failure.status { out["status"] = status }
    return ["failure": out]
}

/// A refusal of the E2E store. `stateUnreadable`: the state file cannot be read (it is kept); `stateFileLocked`: a state that
/// lags the Core, or whose key was lost, cannot be deleted yet (kept; a later start may work); `endToEndStore`: the Keychain or the files failed.
final class EndToEndRefused: Exception, @unchecked Sendable {
    init(_ error: Error) {
        switch error {
        case EndToEndStore.Failure.stateUnreadable:
            super.init(name: "EndToEndRefused", description: "the end-to-end state file cannot be read; it is kept", code: "stateUnreadable")
        case EndToEndStore.Failure.staleLocked:
            super.init(name: "EndToEndRefused", description: "an end-to-end state that must go (it lags the Core, or its key was lost) cannot be deleted yet; it is kept", code: "stateFileLocked")
        case EndToEndStore.Failure.keychain(let status):
            super.init(name: "EndToEndRefused", description: "the Keychain refused the end-to-end key (OSStatus \(status))", code: "endToEndStore")
        default:
            super.init(name: "EndToEndRefused", description: "the end-to-end store failed", code: "endToEndStore")
        }
    }
}

/// The one `Accounts` of the app and the task that turns its events into JavaScript events.
@MainActor final class PhoneHost {
    private var accounts: Accounts?
    private var pump: Task<Void, Never>?
    private let emit: @Sendable (Outgoing) -> Void

    init(emit: @escaping @Sendable (Outgoing) -> Void) { self.emit = emit }

    /// The last create or stop, of any host: they run one at a time. A JavaScript reload makes a new module (and host) while the
    /// old host is still stopping, so the line is shared by all hosts.
    private static var transitions: Task<Void, Never>?

    private static func serialised<T: Sendable>(_ body: @escaping @MainActor () async -> T) async -> T {
        let previous = transitions
        let task = Task { @MainActor in
            await previous?.value
            return await body()
        }
        transitions = Task { _ = await task.value }
        return await task.value
    }

    /// Makes the one `Accounts`. One that exists (of this host, or of the host of a module that a reload left behind) is stopped
    /// first and replaced, so a new JavaScript run never meets a refusal for the old one and the old one never keeps the microphone.
    func create(media: String, microphoneToneHz: Int = 0) async throws {
        let refusal: PhoneRefused? = await Self.serialised { [self] in
            do { try await createNow(media: media, microphoneToneHz: microphoneToneHz); return nil } catch { return error as? PhoneRefused ?? PhoneRefused(.invalidArgument) }
        }
        if let refusal { throw refusal }
    }

    private func createNow(media: String, microphoneToneHz: Int) async throws {
        if let old = Live.host, old !== self { _ = await old.stopNow() }
        if accounts != nil { _ = await stopNow() }
        let made: Accounts
        let synthetic = media == "synthetic"
        // Synthetic media: the Core's test-pattern camera and a 440 Hz microphone tone (as the macOS demo's --synthetic).
        // A tone given by the caller (more than 0) replaces that default, with either media mode.
        let toneHz: UInt32 = microphoneToneHz > 0 ? UInt32(clamping: microphoneToneHz) : (synthetic ? 440 : 0)
        do throws(PhoneError) {
            made = try Accounts(media: synthetic ? .synthetic : .automatic, microphoneToneHz: toneHz)
        } catch { throw PhoneRefused(error) }
        accounts = made
        Live.host = self
        let events = made.events
        let emit = emit
        pump = Task {
            for await event in events {
                let phone = phoneID(event.account)
                switch event.kind {
                case .registration(let registration):
                    emit(registrationOutgoing(phone, registration))
                case .incoming(let call):
                    emit(Outgoing(name: "onCallEvent", payload: ["type": "incoming", "account": phone, "call": callInfo(phone, call)]))
                case .call(let call):
                    emit(Outgoing(name: "onCallEvent", payload: ["type": "call", "account": phone, "call": callInfo(phone, call)]))
                case .mode(let call, let mode):
                    emit(Outgoing(name: "onCallEvent", payload: [
                        "type": "mode", "account": phone, "callId": callID(phone, call), "mode": modeName(mode)]))
                case .message(let message):
                    emit(messageOutgoing(phone, message))
                }
            }
        }
    }

    /// The camera session the `Accounts` shares; nil when no camera runs (or with synthetic media).
    var cameraSession: AVCaptureSession? { accounts?.cameraSession }

    /// The live call a `<PhoneId>/<core id>` names, for the views; nil when there is none.
    func liveCall(_ id: String) -> Call? { try? call(id) }

    private func current() throws -> Accounts {
        guard let accounts else { throw PhoneRefused(.stopped) }
        return accounts
    }

    private func phoneNamed(_ id: String) throws -> Phone {
        let accounts = try current()
        guard let phone = accounts.phones.first(where: { $0.account.map(phoneID) == id }) else {
            throw PhoneRefused(.invalidArgument)
        }
        return phone
    }

    /// The call a `<PhoneId>/<core id>` names; one that is over, or never was, is `noSuchCall`.
    private func call(_ id: String) throws -> Call {
        let accounts = try current()
        guard let slash = id.lastIndex(of: "/"), let number = UInt64(id[id.index(after: slash)...]) else {
            throw PhoneRefused(.noSuchCall)
        }
        let phoneName = String(id[..<slash])
        guard let phone = accounts.phones.first(where: { $0.account.map(phoneID) == phoneName }),
            let call = phone.calls.first(where: { $0.id == number })
        else { throw PhoneRefused(.noSuchCall) }
        return call
    }

    private func refuse(_ body: () throws(PhoneError) -> Void) throws {
        do throws(PhoneError) { try body() } catch { throw PhoneRefused(error) }
    }

    func add(_ account: Phone.Account) throws -> String {
        let accounts = try current()
        do throws(PhoneError) { try accounts.add(account) } catch { throw PhoneRefused(error) }
        return phoneID(account)
    }

    func remove(_ phone: String) async throws {
        let accounts = try current()
        guard let account = accounts.list.first(where: { phoneID($0) == phone }) else { return }
        await accounts.remove(account)
    }

    func list() throws -> [[String: Any]] {
        try current().list.map {
            ["user": $0.user, "password": $0.password, "domain": $0.domain, "port": Int($0.port),
             "transport": transportName($0.transport), "outboundProxy": $0.outboundProxy as Any? ?? NSNull(),
             "caFile": $0.caFile as Any? ?? NSNull()]
        }
    }

    func calls() throws -> [[String: Any]] {
        try current().phones.flatMap { phone in
            let name = phone.account.map(phoneID) ?? ""
            return phone.calls.filter { if case .ended = $0.state { false } else { true } }.map { callInfo(name, $0) }
        }
    }

    func startCall(phone: String, target: String, video: Bool) throws -> String {
        let accounts = try current()
        let found = try phoneNamed(phone)
        guard let account = found.account else { throw PhoneRefused(.invalidArgument) }
        var made: Call?
        try refuse { () throws(PhoneError) in made = try accounts.startCall(from: account, to: target, video: video) }
        guard let made else { throw PhoneRefused(.noSuchCall) }
        return callID(phoneID(account), made)
    }

    func answer(_ id: String, video: Bool) throws { let c = try call(id); try refuse { () throws(PhoneError) in try c.answer(video: video) } }
    func decline(_ id: String) throws { let c = try call(id); try refuse { () throws(PhoneError) in try c.decline() } }
    func hangUp(_ id: String) throws { let c = try call(id); try refuse { () throws(PhoneError) in try c.hangUp() } }
    func hold(_ id: String) throws { let c = try call(id); let a = try current(); try refuse { () throws(PhoneError) in try a.hold(c) } }
    func resume(_ id: String) throws { let c = try call(id); try refuse { () throws(PhoneError) in try c.resume() } }
    func sendDtmf(_ id: String, digits: String) throws { let c = try call(id); try refuse { () throws(PhoneError) in try c.sendDTMF(digits) } }
    func split(_ id: String) throws { let c = try call(id); let a = try current(); try refuse { () throws(PhoneError) in try a.split(c) } }
    func focus(_ id: String) throws { let c = try call(id); let a = try current(); try refuse { () throws(PhoneError) in try a.focus(c) } }

    func merge(_ ids: [String]) throws {
        let a = try current()
        let calls = try ids.map { try call($0) }
        try refuse { () throws(PhoneError) in try a.merge(calls) }
    }

    func setMuted(_ phone: String, _ muted: Bool) throws { try phoneNamed(phone).isMuted = muted }
    func setCameraEnabled(_ phone: String, _ enabled: Bool) throws { try phoneNamed(phone).isCameraEnabled = enabled }

    func stats(_ id: String) async throws -> [String: Any]? {
        let c: Call
        do { c = try call(id) } catch { return nil }
        return await c.stats().map(statsPayload)
    }

    func stop() async -> String? {
        await Self.serialised { [self] in await stopNow() }
    }

    // MARK: End-to-end text

    /// The stores, one per namespace, shared by every host: a reload keeps what a store holds in memory.
    private static var stores: [String: EndToEndStore] = [:]
    /// Per namespace and user: the start that owns the state file now. A failed save of an older start changes nothing.
    private static var generations: [String: Int] = [:]
    /// Per namespace and user: the handling of a failed save that is under way; a new start waits for it.
    private static var failing: [String: Task<Void, Never>] = [:]

    static func store(_ namespace: String) -> EndToEndStore {
        if let store = stores[namespace] { return store }
        let store = EndToEndStore(namespace: namespace)
        stores[namespace] = store
        return store
    }

    private static func slot(_ namespace: String, _ user: String) -> String { "\(namespace)\u{0}\(user)" }

    /// Adds `account` with end-to-end text whose key and state `namespace`'s store keeps. The state is saved on the Core's
    /// thread inside its callback, before it returns; a save that fails stops the account, deletes the file (or leaves the
    /// stale marker) and then tells JavaScript `stateSaveFailed`.
    func addWithEndToEnd(_ account: Phone.Account, namespace: String) async throws -> [String: Any] {
        let slot = Self.slot(namespace, account.user)
        await Self.failing[slot]?.value
        let accounts = try current()
        let id = phoneID(account)
        // A running account owns its file: a start must not read or delete it.
        guard !accounts.list.contains(where: { phoneID($0) == id }) else { throw PhoneRefused(.invalidArgument) }
        let store = Self.store(namespace)
        let start: EndToEndStore.Start
        do { start = try store.start(user: account.user) } catch { throw EndToEndRefused(error) }
        let generation = (Self.generations[slot] ?? 0) + 1
        Self.generations[slot] = generation
        let user = account.user
        let emit = emit
        // The Core's thread: write and return; never the phone, never wait for the main actor.
        let save: @Sendable (Data) -> Void = { blob in
            if store.save(blob, user: user) { return }
            Task { @MainActor in
                await PhoneHost.stateSaveFailed(account, phone: id, slot: slot, generation: generation, store: store, emit: emit)
            }
        }
        do throws(PhoneError) {
            try accounts.add(account, endToEnd: EndToEnd(key: start.key, state: start.state, save: save))
        } catch { throw PhoneRefused(error) }
        return ["phone": id, "newIdentity": start.newIdentity]
    }

    /// A save of the start `generation` failed: the account stops (on whichever host has it now), its file goes, and
    /// JavaScript hears `stateSaveFailed`. Nothing happens when a later start owns the file.
    private static func stateSaveFailed(_ account: Phone.Account, phone: String, slot: String, generation: Int,
                                        store: EndToEndStore, emit: @escaping @Sendable (Outgoing) -> Void) async {
        guard generations[slot] == generation, failing[slot] == nil else { return }
        let handling = Task { @MainActor in
            if let accounts = Live.host?.accounts, accounts.list.contains(account) { await accounts.remove(account) }
            store.saveFailed(user: account.user)
            generations[slot] = generation + 1  // later failures of this start are spent
            emit(Outgoing(name: "onMessageEvent", payload: ["phone": phone, "kind": "stateSaveFailed"]))
        }
        failing[slot] = handling
        await handling.value
        failing[slot] = nil
    }

    private func endToEndPhone(_ phone: String) throws -> (Accounts, Phone.Account, Phone) {
        let accounts = try current()
        let found = try phoneNamed(phone)
        guard let account = found.account else { throw PhoneRefused(.invalidArgument) }
        return (accounts, account, found)
    }

    /// Resolves with `<PhoneId>/<core id>` once the PBX took the text (the `delivered` event names the same id), or with
    /// `sendFailure` when it did not go; other refusals throw their `PhoneError`.
    func sendText(_ phone: String, to peer: String, text: String) async throws -> Any {
        let (accounts, account, _) = try endToEndPhone(phone)
        do {
            let receipt = try await accounts.sendMessage(from: account, to: peer, text: text)
            return messageID(phone, receipt.id)
        } catch let failure as MessageFailure {
            return sendFailure(failure)
        } catch let error as PhoneError {
            throw PhoneRefused(error)
        }
    }

    func decide(_ phone: String, peer: String, safetyNumber: String, accept: Bool) async throws {
        let (_, _, found) = try endToEndPhone(phone)
        do throws(PhoneError) {
            if accept {
                try await found.acceptIdentity(of: peer, safetyNumber: safetyNumber)
            } else {
                try await found.rejectIdentity(of: peer, safetyNumber: safetyNumber)
            }
        } catch { throw PhoneRefused(error) }
    }

    /// nil while no identity of `peer` is trusted (the SDK's `invalidArgument`).
    func safetyNumber(_ phone: String, peer: String) throws -> String? {
        let (_, _, found) = try endToEndPhone(phone)
        do throws(PhoneError) {
            return try found.safetyNumber(for: peer)
        } catch .invalidArgument {
            return nil
        } catch { throw PhoneRefused(error) }
    }

    /// Deletes the key, state and marker of `user` under `namespace`; refused (`wrongState`) while an account of `user` runs.
    func forgetEndToEnd(namespace: String, user: String) async throws {
        let slot = Self.slot(namespace, user)
        await Self.failing[slot]?.value
        if let accounts, accounts.list.contains(where: { $0.user == user }) { throw PhoneRefused(.wrongState) }
        Self.generations[slot] = (Self.generations[slot] ?? 0) + 1  // a late failure of an old start leaves the next one alone
        do { try Self.store(namespace).forget(user: user) } catch { throw EndToEndRefused(error) }
    }

    private func stopNow() async -> String? {
        guard let accounts else { return nil }
        self.accounts = nil
        if Live.host === self { Live.host = nil }
        let refusal = await accounts.stop()
        // The events end once the Bridge has stopped; after a refusal they stay open, so the pump is cancelled instead of awaited forever.
        if refusal != nil { pump?.cancel() }
        _ = await pump?.value
        pump = nil
        return refusal.map { "\($0)" }
    }
}

/// What the module shares with the tasks it starts (the host, made on first use, and the module that sends the events).
private final class Shared: @unchecked Sendable {
    var host: PhoneHost?
    weak var module: WiseSipExpoModule?

    @MainActor func makeHost() -> PhoneHost {
        if let host { return host }
        let host = PhoneHost { [weak self] out in
            self?.module?.sendEvent(out.name, out.payload)
        }
        self.host = host
        return host
    }
}

private final class UncheckedPromise: @unchecked Sendable {
    let promise: Promise
    init(_ promise: Promise) { self.promise = promise }
}

public final class WiseSipExpoModule: Module {
    private let shared = Shared()

    /// Runs `body` on the main actor (where `Accounts` lives) and settles `promise` with what it returns or throws.
    private func run(_ promise: Promise, _ body: @escaping @MainActor @Sendable (PhoneHost) async throws -> Any?) {
        let shared = shared
        shared.module = self
        let box = UncheckedPromise(promise)
        Task { @MainActor in
            do {
                nonisolated(unsafe) let value = try await body(shared.makeHost())
                box.promise.resolve(value)
            } catch {
                box.promise.reject(error)
            }
        }
    }

    public func definition() -> ModuleDefinition {
        Name("WiseSipExpo")

        Events("onRegistrationChanged", "onCallEvent", "onMessageEvent")

        // A JavaScript reload or the end of the app destroys the module: the phone stops, so no account stays registered.
        OnDestroy {
            let shared = self.shared
            Task { @MainActor in _ = await shared.host?.stop() }
        }

        AsyncFunction("createAccounts") { (media: String, microphoneToneHz: Int, promise: Promise) in
            self.run(promise) { host in try await host.create(media: media, microphoneToneHz: microphoneToneHz); return nil }
        }

        AsyncFunction("add") { (account: AccountRecord, promise: Promise) in
            let account = account.account
            self.run(promise) { host in try host.add(account) }
        }

        AsyncFunction("addWithEndToEnd") { (account: AccountRecord, namespace: String, promise: Promise) in
            let account = account.account
            self.run(promise) { host in try await host.addWithEndToEnd(account, namespace: namespace) }
        }

        AsyncFunction("sendText") { (phone: String, to: String, text: String, promise: Promise) in
            self.run(promise) { host in try await host.sendText(phone, to: to, text: text) }
        }

        AsyncFunction("acceptIdentity") { (phone: String, peer: String, safetyNumber: String, promise: Promise) in
            self.run(promise) { host in try await host.decide(phone, peer: peer, safetyNumber: safetyNumber, accept: true); return nil }
        }

        AsyncFunction("rejectIdentity") { (phone: String, peer: String, safetyNumber: String, promise: Promise) in
            self.run(promise) { host in try await host.decide(phone, peer: peer, safetyNumber: safetyNumber, accept: false); return nil }
        }

        AsyncFunction("safetyNumber") { (phone: String, peer: String, promise: Promise) in
            self.run(promise) { host in try host.safetyNumber(phone, peer: peer) }
        }

        AsyncFunction("forgetEndToEnd") { (namespace: String, user: String, promise: Promise) in
            self.run(promise) { host in try await host.forgetEndToEnd(namespace: namespace, user: user); return nil }
        }

        AsyncFunction("remove") { (phone: String, promise: Promise) in
            self.run(promise) { host in try await host.remove(phone); return nil }
        }

        AsyncFunction("list") { (promise: Promise) in
            self.run(promise) { host in try host.list() }
        }

        AsyncFunction("calls") { (promise: Promise) in
            self.run(promise) { host in try host.calls() }
        }

        AsyncFunction("startCall") { (phone: String, target: String, video: Bool, promise: Promise) in
            self.run(promise) { host in try host.startCall(phone: phone, target: target, video: video) }
        }

        AsyncFunction("answer") { (call: String, video: Bool, promise: Promise) in
            self.run(promise) { host in try host.answer(call, video: video); return nil }
        }

        AsyncFunction("decline") { (call: String, promise: Promise) in
            self.run(promise) { host in try host.decline(call); return nil }
        }

        AsyncFunction("hangUp") { (call: String, promise: Promise) in
            self.run(promise) { host in try host.hangUp(call); return nil }
        }

        AsyncFunction("hold") { (call: String, promise: Promise) in
            self.run(promise) { host in try host.hold(call); return nil }
        }

        AsyncFunction("resume") { (call: String, promise: Promise) in
            self.run(promise) { host in try host.resume(call); return nil }
        }

        AsyncFunction("sendDtmf") { (call: String, digits: String, promise: Promise) in
            self.run(promise) { host in try host.sendDtmf(call, digits: digits); return nil }
        }

        AsyncFunction("merge") { (calls: [String], promise: Promise) in
            self.run(promise) { host in try host.merge(calls); return nil }
        }

        AsyncFunction("split") { (call: String, promise: Promise) in
            self.run(promise) { host in try host.split(call); return nil }
        }

        AsyncFunction("focus") { (call: String, promise: Promise) in
            self.run(promise) { host in try host.focus(call); return nil }
        }

        AsyncFunction("setMuted") { (phone: String, muted: Bool, promise: Promise) in
            self.run(promise) { host in try host.setMuted(phone, muted); return nil }
        }

        AsyncFunction("setCameraEnabled") { (phone: String, enabled: Bool, promise: Promise) in
            self.run(promise) { host in try host.setCameraEnabled(phone, enabled); return nil }
        }

        AsyncFunction("stats") { (call: String, promise: Promise) in
            self.run(promise) { host in try await host.stats(call) }
        }

        AsyncFunction("stop") { (promise: Promise) in
            self.run(promise) { host in await host.stop() }
        }

        View(WiseSipVideoView.self) {
            Events("onFrames")
            Prop("callId") { (view: WiseSipVideoView, id: String) in
                MainActor.assumeIsolated { view.setCall(id) }
            }
            Prop("scaling") { (view: WiseSipVideoView, scaling: String) in
                MainActor.assumeIsolated { view.setScaling(scaling) }
            }
        }

        View(WiseSipPreviewView.self) {}
    }
}
