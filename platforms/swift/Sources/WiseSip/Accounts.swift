import AVFoundation
import Foundation
import Observation

/// Several accounts at once: one phone for each, all legs of one Bridge (the Core's audio hub). The call that
/// has the focus is heard and spoken to; `merge` joins calls into a conference, `split` takes one out of it.
///
/// Call ids are per phone (two phones both have call 1), so every event names its account.
///
/// Call `stop()` when you are done: it stops every phone and then the Bridge, in order, and tells you if the Bridge refuses.
/// An `Accounts` that is only dropped is cleaned up as far as it can be: its devices (microphone, speaker, camera) are
/// stopped, its `events` stream ends, and its phones and its Bridge are stopped in the background (never on a Core thread)
/// once nothing else holds them, the Bridge after its last phone. A phone, a call or a stream that the app keeps keeps
/// its native phone running until the app lets it go; then it is stopped too. A drop gives no result and no order with
/// what follows it: use `stop()` when that matters. In particular a process that exits right after the drop does not
/// unregister its phones (the stop runs in the background and the exit may come first): **await `stop()` before the app
/// exits.**
///
/// Keep the `Accounts` for as long as you want its calls, not only a `Call` or a `Phone` of it: its devices go with it.
///
/// The shared devices close as those of a `Phone` do: nothing waits for a close that hangs, except the next start of the
/// same device. Until it returns, later calls of every account are without that device (no microphone and no speaker, or
/// no camera), and nothing tells you so. What may be waited for is one push to the Core that is already running: the
/// beginning of a close, and a change of who gets the camera's pictures (a camera switched, a call held, begun or ended, a
/// remove), wait for that device's own. With four video phones a picture took 4 to 20 ms (measured on a Mac), and it takes
/// longer if the system stalls the thread that pushes it.
///
/// What a command means for sound and pictures (`focus`, `merge`, `split`, a resume, an unmute, the switch of a camera),
/// and which one item may still go out then, is told at `Phone`.
@MainActor @Observable public final class Accounts {
    /// What the Bridge does with the audio of a call. `.idle`: the call is not active. `.held`: on hold.
    /// `.private`: the one call that is heard and spoken to. `.merged`: in the conference.
    public enum Mode: Sendable, Equatable { case idle, held, `private`, merged }

    public struct Event: Sendable {
        public let account: Phone.Account
        public let kind: Kind
    }

    public enum Kind: Sendable {
        case registration(Phone.Registration)
        /// A call rings: the first event of a ringing call; `.call` follows only for its later changes.
        case incoming(Call)
        /// A call appeared or changed (state, hold, end); a ringing call's first state is its `.incoming`.
        case call(Call)
        /// The Bridge changed what it does with the audio of this call.
        case mode(Call, Mode)
        /// A message event of this account's phone (see `MessageEvent`).
        case message(MessageEvent)
    }

    public private(set) var phones: [Phone] = []

    /// The session of the camera that runs while any active call has video (`.automatic` only; nil otherwise),
    /// for a preview. The same session is each phone's `cameraSession`.
    public private(set) var cameraSession: AVCaptureSession?

    /// The accounts, in the order they were added.
    public var list: [Phone.Account] { phones.compactMap(\.account) }

    /// Registration, calls, modes and messages of every phone, each tagged with its account; finished by `stop()`.
    public nonisolated let events: AsyncStream<Event>

    @ObservationIgnored private let eventContinuation: AsyncStream<Event>.Continuation
    @ObservationIgnored private let bridge: any BridgeBridging
    @ObservationIgnored private let deviceAudio: BridgeMedia
    @ObservationIgnored private let media: MediaOptions
    @ObservationIgnored let pictures: PictureSinks
    @ObservationIgnored private let makeCore:
        @MainActor (Phone.Account, _ messageTypes: [String], _ endToEnd: EndToEnd?) throws(PhoneError) -> any CoreBridging
    @ObservationIgnored private nonisolated let audioBox = AudioHandlerBox()
    /// The key each phone is known by in the Bridge (for `router`).
    @ObservationIgnored private var keys: [ObjectIdentifier: UInt] = [:]
    /// The leg's mode for each phone (R3).
    @ObservationIgnored private var modes: [ObjectIdentifier: Mode] = [:]
    /// Hands the Bridge's modes, on the Core's thread, to the queue of the phone they name.
    @ObservationIgnored private nonisolated let router = ModeRouter()
    /// Set when `stop` begins; read from any thread by `pushAudio`.
    @ObservationIgnored private nonisolated let stopFlag = StopFlag()
    @ObservationIgnored private var stopped: Bool {
        get { stopFlag.isSet }
        set { stopFlag.set(newValue) }
    }
    @ObservationIgnored private var stopTask: Task<PhoneError?, Never>?
    @ObservationIgnored private var phonesStopped = false
    @ObservationIgnored private var removals: [Task<Void, Never>] = []
    /// Ringing calls whose `.incoming` event went out and whose first `.call` is still to be swallowed.
    @ObservationIgnored private var announced: Set<ObjectIdentifier> = []

    /// For tests that need no message settings: the core is made from the account alone.
    convenience init(
        bridge: any BridgeBridging, media: MediaOptions, drivers: MediaDrivers = .system,
        makeCore: @escaping @MainActor (Phone.Account) throws(PhoneError) -> any CoreBridging
    ) {
        self.init(bridge: bridge, media: media, drivers: drivers) { account, _, _ throws(PhoneError) in
            try makeCore(account)
        }
    }

    init(
        bridge: any BridgeBridging, media: MediaOptions, drivers: MediaDrivers = .system,
        makeCoreFor makeCore: @escaping @MainActor (Phone.Account, [String], EndToEnd?) throws(PhoneError) -> any CoreBridging
    ) {
        self.bridge = bridge
        let pictures = PictureSinks()
        let deviceAudio = BridgeMedia(mode: media, bridge: bridge, drivers: drivers, pictures: pictures)
        self.deviceAudio = deviceAudio
        self.media = media
        self.pictures = pictures
        self.makeCore = makeCore
        (events, eventContinuation) = AsyncStream.makeStream(bufferingPolicy: .unbounded)
        // Both callbacks run on a Core thread: they only append and return; each phone's own task, on the main actor,
        // reads its events and its modes from one queue, in the order the Core gave them.
        let router = router
        bridge.onMode = { phone, mode in router.route(key: phone, mode) }
        let box = audioBox
        bridge.onAudio = { samples, rate in
            deviceAudio.play(samples)
            box.deliver(samples, rate: rate)
        }
        deviceAudio.onCameraSession = { [weak self] session in self?.setCameraSession(session) }
    }

    /// `microphoneToneHz` non-zero: the Bridge's microphone is that tone (for tests and demos).
    public convenience init(media: MediaOptions = .automatic, microphoneToneHz: UInt32 = 0) throws(PhoneError) {
        try self.init(media: media, microphoneToneHz: microphoneToneHz, networks: systemNetworks)
    }

    /// The phones of accounts that follow the device's networks watch `networks`.
    convenience init(media: MediaOptions, microphoneToneHz: UInt32 = 0, networks: @escaping NetworkSource) throws(PhoneError) {
        let bridge = try BridgeCore(playbackRate: 48000, toneHz: microphoneToneHz)
        self.init(bridge: bridge, media: media, makeCoreFor: { account, messageTypes, endToEnd throws(PhoneError) in
            guard let handle = bridge.handle else { throw .stopped }
            return try CoreBridge(
                config: CoreConfig(account: account, messageTypes: messageTypes, bridge: handle, endToEnd: endToEnd),
                save: endToEnd?.save, networks: networks)
        })
    }

    deinit {
        // Dropped without `stop`: the devices stop with it, and the Bridge's callbacks (which the Core keeps until the
        // Bridge is stopped) let go of what they hold.
        let devices = deviceAudio
        devices.ownerGone()
        bridge.onAudio = nil
        bridge.onMode = nil
        eventContinuation.finish()
        Task { @MainActor in devices.stopAll() }
    }

    // MARK: Accounts

    /// Starts a phone for `account` as a leg of the Bridge and returns at once; its registration comes as an
    /// event. `.invalidArgument` for an account whose user and domain are already here.
    ///
    /// `messageTypes`: the Content-Types of the messages the phone accepts, as for `Phone.init`. `endToEnd`: the phone's
    /// end-to-end key and state, with the `save` closure the Core calls (see `EndToEnd` for what it may and may not do);
    /// without it `sendMessage(from:to:text:)` throws `.wrongState`. The phone's messages come as `Kind.message` events of
    /// `events`; the `Phone.messages` of a phone that `Accounts` owns yields nothing.
    @discardableResult
    public func add(
        _ account: Phone.Account, messageTypes: [String] = ["text/plain"], endToEnd: EndToEnd? = nil
    ) throws(PhoneError) -> Phone {
        guard !stopped else { throw .stopped }
        guard phone(for: account) == nil else { throw .invalidArgument }
        // The Core may tell a mode of the phone before `ws_phone_start` has returned its key: modes wait only for as long
        // as this call, and only for the key this call registers.
        router.beginStart()
        defer { router.endStart() }
        let core = try makeCore(account, messageTypes, endToEnd)
        if media == .synthetic { core.setInputs(audio: .feed, video: .synthetic) }
        let phone = Phone(core: core, media: .custom, account: account, endToEnd: endToEnd, keepsMessages: false)
        phone.owner = self
        pictures.add(phone)
        if let cameraSession { phone.media.onCameraSession?(cameraSession) }
        keys[ObjectIdentifier(phone)] = core.phoneKey
        router.register(key: core.phoneKey, core)
        phone.onLegMode = { [weak self, weak phone] mode in
            guard let self, let phone else { return }
            self.legMode(phone, mode)
        }
        phone.onUpdate = { [weak self, weak phone] update in
            guard let self, let phone else { return }
            self.updated(phone, update)
        }
        phone.onEnding = { [weak self, weak phone] call in
            guard let self, let phone else { return }
            self.ending(call, of: phone)
        }
        phone.onCameraSwitch = { [weak self] in self?.syncAudio() }
        let key = core.phoneKey
        phone.onCoreStopped = { [router] in router.freed(key: key) }
        phones.append(phone)
        return phone
    }

    /// Stops the phone of `account` (its calls end) and takes it out; the others go on. The phone is out of
    /// the list before it stops, so no command can reach it while the Core frees it, and it no longer counts for the shared
    /// devices (the microphone, the speaker and the camera close at once if no other active call needs them) nor for the
    /// camera's pictures. A second `remove` of the same account, while the first is still stopping the phone, returns at
    /// once (the account is no longer there); `stop()` waits for every removal that is running or begins meanwhile.
    public func remove(_ account: Phone.Account) async {
        guard let phone = phone(for: account) else { return }
        phones.removeAll { $0 === phone }
        pictures.remove(phone)
        modes[ObjectIdentifier(phone)] = nil
        syncAudio()
        // The removed phone is no camera consumer any more, whatever the shared camera does for the others.
        phone.media.onCameraSession?(nil)
        // Its modes are over: what the Core says of its pointer until the phone is freed is for no one, and a phone
        // that got the pointer meanwhile keeps its own route (retire takes the route only from this phone).
        if let key = keys[ObjectIdentifier(phone)] { router.retire(key: key, phone.legCore) }
        let stopping = Task { @MainActor in await phone.stop() }
        removals.append(stopping)
        await stopping.value
        keys[ObjectIdentifier(phone)] = nil
        phone.onCoreStopped = nil
        phone.onLegMode = nil
        phone.onUpdate = nil
        phone.onEnding = nil
        phone.onCameraSwitch = nil
        removals.removeAll { $0 == stopping }
    }

    /// Sends an end-to-end encrypted text from `account` and returns when the PBX has taken it; the far end's
    /// `.message(.delivered)` comes as an event of `account`, and can come before this call returns. As `Phone.sendMessage(to:text:)`, which see for the
    /// errors, plus `.invalidArgument` for an account that is not here and `.stopped` once `stop()` has begun.
    /// `.wrongState` for an account added without `endToEnd`. The SDK logs nothing of the text.
    public func sendMessage(from account: Phone.Account, to peer: String, text: String) async throws -> MessageReceipt {
        guard !stopped else { throw PhoneError.stopped }
        guard let phone = phone(for: account) else { throw PhoneError.invalidArgument }
        return try await phone.sendMessage(to: peer, text: text)
    }

    /// Sends a message (a SIP MESSAGE, not encrypted) from `account` and returns when the far end has taken it. As
    /// `Phone.sendMessage(to:contentType:body:)`, plus `.invalidArgument` for an account that is not here and
    /// `.stopped` once `stop()` has begun. Works during a call; the SDK logs nothing of the body.
    public func sendMessage(from account: Phone.Account, to target: String, contentType: String, body: Data) async throws
        -> MessageReceipt
    {
        guard !stopped else { throw PhoneError.stopped }
        guard let phone = phone(for: account) else { throw PhoneError.invalidArgument }
        return try await phone.sendMessage(to: target, contentType: contentType, body: body)
    }

    // MARK: Calls

    public func startCall(from account: Phone.Account, to target: String, video: Bool = true) throws(PhoneError)
        -> Call
    {
        guard !stopped else { throw .stopped }
        guard let phone = phone(for: account) else { throw .invalidArgument }
        return try phone.startCall(to: target, video: video)
    }

    public func dial(from account: Phone.Account, to target: String, video: Bool = true) async throws -> Call {
        guard !stopped else { throw PhoneError.stopped }
        guard let phone = phone(for: account) else { throw PhoneError.invalidArgument }
        return try await phone.dial(target, video: video)
    }

    /// Joins the calls into one conference. Every call is checked before the Bridge is asked, so a refusal changes
    /// nothing. With several causes the error is the same wherever the calls stand in the list: `.invalidArgument` (a call
    /// of no phone here) first, then `.stopped` (a call of a phone that was stopped; after `stop()` has begun every
    /// call), then `.noSuchCall` (a call that has ended, is not its phone's current call, or belongs to a removed
    /// phone). Other refusals of the Core arrive unchanged (`.wrongState` for a call that is not active).
    public func merge(_ calls: [Call]) throws(PhoneError) {
        guard !stopped else { throw .stopped }
        // Every call is checked before the Bridge is asked, and the error does not depend on where the calls stand in the
        // list: `.invalidArgument` (a call of no phone here) first, then `.stopped`, then `.noSuchCall`.
        var cores: [any CoreBridging] = []
        var worst: PhoneError?
        func rank(_ error: PhoneError) -> Int { error == .invalidArgument ? 0 : error == .stopped ? 1 : 2 }
        for call in calls {
            do throws(PhoneError) { cores.append(try core(of: call)) } catch {
                if worst.map({ rank(error) < rank($0) }) ?? true { worst = error }
            }
        }
        if let worst { throw worst }
        try bridge.merge(cores, calls: calls.map(\.id))
    }

    /// Every routing command names the call (the Core checks it against the leg's current call in the same step), so a
    /// call that ended there is never taken for the phone's next call. `.noSuchCall` does not prove that a call has
    /// ended: a live call that is not the phone's current one gets it too.
    ///
    /// Takes `call` out of the conference: it is heard and spoken to alone, the others are held.
    public func split(_ call: Call) throws(PhoneError) {
        guard !stopped else { throw .stopped }
        try bridge.split(try core(of: call), call: call.id)
    }

    /// Gives `call` the focus; the others are held.
    public func focus(_ call: Call) throws(PhoneError) {
        guard !stopped else { throw .stopped }
        try bridge.focus(try core(of: call), call: call.id)
    }

    /// Holds `call` (it is neither heard nor spoken to).
    public func hold(_ call: Call) throws(PhoneError) {
        guard !stopped else { throw .stopped }
        // A Bridge command by call id (`ws_bridge_hold_call`): the Core checks the id against the leg's current call, so a
        // call that has ended there is refused (`.noSuchCall`) even when its end is still queued here, and a call that is
        // held already is held again with success (it also retries SIP after a failed hold). It is always sent: no
        // answer is assumed from what the app sees of the call.
        try bridge.hold(try core(of: call), call: call.id)
    }

    // MARK: Audio

    /// What the local user hears: the Bridge's audio, mono 16-bit, 20 ms a buffer, at 48000 Hz; called on a Core
    /// thread (the Bridge's events thread, which also tells the modes): it must not wait for anything, least of all for a
    /// thread that is stopping a phone or the Bridge or that waits for another callback (the Core's rule for callbacks).
    /// It may call `pushAudio` (the Core allows `ws_bridge_push_audio` in the Bridge's callbacks); `stop`, `remove` and
    /// anything that waits for a stop it may not.
    public nonisolated var onAudio: (@Sendable (AVAudioPCMBuffer) -> Void)? {
        get { audioBox.handler }
        set { audioBox.handler = newValue }
    }

    /// The local user's microphone: 16-bit PCM, mono or interleaved stereo, at 8000, 16000, 44100 or 48000 Hz.
    /// Callable from any thread, also from `onAudio`. Returns why the Core refused it, if it did.
    @discardableResult
    public nonisolated func pushAudio(_ buffer: AVAudioPCMBuffer) -> PhoneError? {
        guard !stopFlag.isSet else { return .stopped }
        do throws(PhoneError) {
            try bridge.pushAudio(buffer)
            return nil
        } catch { return error }
    }

    /// Closes the devices first, then asks every phone to stop at once (also the ones a removal is stopping), waits for them
    /// and for every removal, then stops the Bridge. After a successful stop `list` and
    /// `phones` are empty and `events` has ended, after everything that was decided before. After a refused Bridge stop
    /// `list` and `phones` still show the phones (they are stopped, not gone) and `events` stays open. From the first call on,
    /// every command fails with `.stopped`. Returns the first failure: the Bridge's refusal to stop. A second call
    /// waits for the first and returns its result; after a refusal `events` stays open, a later call tries the Bridge
    /// again, and the callbacks the Core may still make stay alive until a stop succeeds.
    @discardableResult
    public func stop() async -> PhoneError? {
        if let running = stopTask { return await running.value }
        stopped = true
        // The devices close first (R17): the microphone, the speaker and the camera do not wait for any phone to stop, and
        // they stay closed (`syncAudio` keeps them so once the stop has begun). No picture is pushed any more either.
        deviceAudio.stopAll()
        pictures.closeAll()
        let task = Task { @MainActor [self] () -> PhoneError? in
            if !phonesStopped {
                // Then every phone is asked to stop at once (a removal that is running is stopping its own phone
                // already); then all are waited for, and every removal, also one that begins meanwhile, so that the Bridge is
                // never stopped while a phone is still stopping. One phone with a silent server takes about 5 s: ten in a
                // row would take about 50 s.
                let stopping = phones.map { phone in Task { @MainActor in await phone.stop() } }
                for stop in stopping { await stop.value }
                while let removal = removals.first {
                    await removal.value
                    if removals.first == removal { removals.removeFirst() }
                }
                for phone in phones {
                    phone.onUpdate = nil
                    phone.onEnding = nil
                    phone.onCameraSwitch = nil
                }
                deviceAudio.stopAll()
                phonesStopped = true
            }
            var first: PhoneError?
            do throws(PhoneError) { try await bridge.stop() } catch { first = error }
            if first == nil {
                // Nothing more comes from the Core, and every phone has delivered its queue (its stop waited for it).
                for phone in phones { pictures.remove(phone) }
                phones.removeAll()
                keys.removeAll()
                modes.removeAll()
                router.removeAll()
                eventContinuation.finish()
            }
            return first
        }
        stopTask = task
        let result = await task.value
        if result != nil { stopTask = nil }
        return result
    }

    // MARK: Inside

    private func setCameraSession(_ session: AVCaptureSession?) {
        cameraSession = session
        for phone in phones { phone.media.onCameraSession?(session) }
    }

    private func phone(for account: Phone.Account) -> Phone? {
        phones.first { $0.account?.user == account.user && $0.account?.domain == account.domain }
    }

    /// The leg a routing command on `call` goes to. The call must be its phone's current call: one that has ended,
    /// one of a phone that was removed (and added again), and one that is not the call the phone is in are
    /// `.noSuchCall`; a phone that is stopped, or stopping, is `.stopped`; a call of no phone of these `Accounts` is
    /// `.invalidArgument`. Nothing is changed by a refusal.
    private func core(of call: Call) throws(PhoneError) -> any CoreBridging {
        guard call.owner === self else { throw .invalidArgument }
        guard let phone = call.phone, phones.contains(where: { $0 === phone }) else { throw .noSuchCall }
        guard !phone.stopBegun else { throw .stopped }
        guard phone.currentCall === call else { throw .noSuchCall }
        return phone.legCore
    }

    private func updated(_ phone: Phone, _ update: Phone.Update) {
        guard let account = phone.account else { return }
        func send(_ kind: Kind) { eventContinuation.yield(Event(account: account, kind: kind)) }
        switch update {
        case .registration(let registration): send(.registration(registration))
        case .message(let event): send(.message(event))
        case .incoming(let call):
            announced.insert(ObjectIdentifier(call))
            send(.incoming(call))
        case .call(let call):
            // The ringing call's first state was its `.incoming`.
            if announced.remove(ObjectIdentifier(call)) == nil { send(.call(call)) }
            syncAudio()
            if case .ended = call.state, !phone.calls.contains(where: { $0.state == .active }) {
                // The leg's mode belonged to the call that ended; the next call starts from what the Bridge says then.
                modes[ObjectIdentifier(phone)] = nil
            }
            refreshModes(of: phone)
        }
    }

    /// A call is about to show its end: its leg mode is over, so it is idle first (one mode event, before its last
    /// event). A mode the Bridge gives later finds no such call and names nothing.
    private func ending(_ call: Call, of phone: Phone) {
        guard let account = phone.account, call.mode != .idle else { return }
        call.mode = .idle
        eventContinuation.yield(Event(account: account, kind: .mode(call, .idle)))
    }

    /// The device audio runs while any call of any phone is active.
    private func syncAudio() {
        syncPictures()
        if stopped {  // once the stop has begun the devices stay closed, whatever the calls still do
            deviceAudio.stopAll()
            return
        }
        let active = phones.flatMap(\.calls).filter { $0.state == .active }
        let camera = phones.contains { $0.isCameraEnabled && $0.newestActiveCall?.hasVideo == true }
        deviceAudio.update(activeCalls: active.count, video: active.contains { $0.hasVideo }, cameraWanted: camera)
    }

    /// Who is given the shared camera's pictures: the phones with an active video call whose camera is on and that is not
    /// held. Nobody once the stop has begun.
    private func syncPictures() {
        for phone in phones {
            let call = phone.newestActiveCall
            let wanted = !stopped && phone.isCameraEnabled && call?.hasVideo == true && call?.mode != .held
            pictures.allow(phone, for: wanted ? call?.id : nil)
        }
    }

    /// The Bridge's mode of `phone`'s leg, read from the phone's own queue after the events that came before it.
    private func legMode(_ phone: Phone, _ mode: LegMode) {
        modes[ObjectIdentifier(phone)] = switch mode {
        case .idle: .idle
        case .held: .held
        case .private: .private
        case .merged: .merged
        }
        if phones.contains(where: { $0 === phone }) { refreshModes(of: phone) }
    }

    /// The Bridge's mode is that of the leg, so it belongs to the phone's active call; every other call is idle.
    private func refreshModes(of phone: Phone) {
        guard let account = phone.account else { return }
        let live = phone.newestActiveCall
        let leg = modes[ObjectIdentifier(phone)] ?? .idle
        for call in phone.calls {
            let target: Mode = call === live ? leg : .idle
            guard call.mode != target else { continue }
            call.mode = target
            eventContinuation.yield(Event(account: account, kind: .mode(call, target)))
        }
        syncPictures()
    }
}

/// The Bridge's modes, from the Core's thread to the queue of the phone each names. Nothing here blocks: it only
/// appends, and it holds no phone (a dropped `Accounts` frees them).
///
/// Which phone a mode is for is decided by its key, with these rules, so that a mode never reaches another phone:
/// - a key belongs to the phone registered under it; a phone that is removed gives its key up (`retire`) at once, only
///   if the key is still its own (a phone that got the same pointer keeps it), and modes for a retired key are dropped
///   until the Core has freed the phone (`freed`) or a new phone is registered under it;
/// - a mode for a key nobody owns waits only while a phone is being started (`beginStart` to `endStart`: the Core may
///   tell it before `ws_phone_start` returns its key) and only for that phone's registration; whatever still waits when
///   the start ends is dropped.
private final class ModeRouter: @unchecked Sendable {
    /// What the router knows of a phone: whose key it is, and where its modes go. It holds nothing of the Core itself, so
    /// calling a sink on a Core thread can never release the last reference to a phone (its deinit would stop the phone
    /// from inside a callback, which the Core refuses).
    private struct Entry {
        let owner: ObjectIdentifier
        let sink: @Sendable (LegMode) -> Void
    }
    private let lock = NSLock()
    private var cores: [UInt: Entry] = [:]
    private var retired: Set<UInt> = []
    private var waiting: [UInt: [LegMode]] = [:]
    private var starting = 0

    func route(key: UInt, _ mode: LegMode) {
        lock.withLock {
            guard !retired.contains(key) else { return }
            if let entry = cores[key] {
                entry.sink(mode)
            } else if starting > 0 {
                waiting[key, default: []].append(mode)
            }
        }
    }

    func beginStart() { lock.withLock { starting += 1 } }

    func endStart() {
        lock.withLock {
            starting -= 1
            if starting == 0 { waiting.removeAll() }
        }
    }

    func register(key: UInt, _ core: any CoreBridging) {
        guard key != 0 else { return }
        lock.withLock {
            let entry = Entry(owner: ObjectIdentifier(core), sink: core.modeSink)
            cores[key] = entry
            retired.remove(key)
            for mode in waiting.removeValue(forKey: key) ?? [] { entry.sink(mode) }
        }
    }

    /// `core` gives `key` up, if the key is still its own.
    func retire(key: UInt, _ core: any CoreBridging) {
        lock.withLock {
            guard cores[key]?.owner == ObjectIdentifier(core) else { return }
            cores[key] = nil
            retired.insert(key)
        }
    }

    /// The Core has freed the phone that had `key`: no mode names it any more.
    func freed(key: UInt) {
        lock.withLock { if cores[key] == nil { retired.remove(key) } }
    }

    func removeAll() {
        lock.withLock {
            cores.removeAll()
            retired.removeAll()
            waiting.removeAll()
        }
    }
}

/// Whether `stop` has begun; `pushAudio` reads it on any thread.
private final class StopFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var value = false
    var isSet: Bool { lock.withLock { value } }
    func set(_ new: Bool) { lock.withLock { value = new } }
}

/// The handler of `Accounts.onAudio`, read on a Core thread and set on any.
private final class AudioHandlerBox: @unchecked Sendable {
    private let lock = NSLock()
    private var current: (@Sendable (AVAudioPCMBuffer) -> Void)?

    var handler: (@Sendable (AVAudioPCMBuffer) -> Void)? {
        get { lock.withLock { current } }
        set { lock.withLock { current = newValue } }
    }

    func deliver(_ samples: [Int16], rate: UInt32) {
        guard let handler, !samples.isEmpty,
            let format = AVAudioFormat(
                commonFormat: .pcmFormatInt16, sampleRate: Double(rate), channels: 1, interleaved: true),
            let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(samples.count)),
            let data = buffer.int16ChannelData
        else { return }
        buffer.frameLength = AVAudioFrameCount(samples.count)
        samples.withUnsafeBufferPointer { data[0].update(from: $0.baseAddress!, count: samples.count) }
        handler(buffer)
    }
}
