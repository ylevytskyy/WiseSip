import AVFoundation
import CWiseSip
import CoreVideo
import Foundation

/// What the Core is started with.
/// `bridge` is a Core pointer, which is safe to move between threads: `@unchecked Sendable`.
struct CoreConfig: @unchecked Sendable, Equatable {
    enum Transport: Sendable, Equatable { case udp, tcp, tls }

    var user: String
    var password: String
    var domain: String
    var port: UInt16 = 5060
    var transport: Transport = .udp
    /// The rate of `onAudio`: 8000, 16000 or 48000.
    var playbackRate: UInt32 = 48000
    var outboundProxy: String?
    /// For TLS: a PEM file of the CAs to trust; on macOS besides the system's roots, which are not found on iOS.
    var caFile: String?
    var mediaEncryption: Phone.MediaEncryption = .off
    var keyExchange: Phone.KeyExchange = .sdes
    var ice: Phone.ICE = .off
    var iceServers: [Phone.ICEServer] = []
    var followsNetworkChanges = false
    /// Non-zero: the phone sends this tone instead of a microphone (a plain phone only).
    var toneHz: UInt32 = 0
    /// The Content-Types of the messages the phone accepts; empty: the Core's default, `text/plain`.
    var messageTypes: [String] = ["text/plain"]
    /// End-to-end text: the app's key and its saved state (the save closure is not part of the config).
    var e2eKey: Data?
    var e2eState: Data?
    /// The Bridge this phone is a leg of (`BridgeCore.handle`); it must outlive the phone.
    var bridge: OpaquePointer?
}

extension CoreConfig {
    /// The `media_encryption` and `key_exchange` of `WsPhoneConfig`.
    var encryption: (media_encryption: Int32, key_exchange: Int32) {
        let encryption =
            switch mediaEncryption {
            case .off: WS_MEDIA_ENCRYPTION_OFF
            case .optional: WS_MEDIA_ENCRYPTION_OPTIONAL
            case .required: WS_MEDIA_ENCRYPTION_REQUIRED
            }
        let keys =
            switch keyExchange {
            case .sdes: WS_KEY_EXCHANGE_SDES
            case .dtls: WS_KEY_EXCHANGE_DTLS
            }
        return (Int32(encryption), Int32(keys))
    }

    /// The `ice` of `WsPhoneConfig`.
    var iceValue: Int32 {
        switch ice {
        case .off: Int32(WS_ICE_OFF)
        case .on: Int32(WS_ICE_ON)
        case .relayOnly: Int32(WS_ICE_RELAY_ONLY)
        }
    }

    /// Runs `body` with the servers as the C interface takes them; they are valid until it returns.
    static func withICEServers<R>(
        _ servers: [Phone.ICEServer], _ body: (UnsafePointer<UnsafePointer<WsIceServer>?>?, Int) -> R
    ) -> R {
        let texts = servers.map { (host: strdup($0.host), user: strdup($0.user), password: strdup($0.password)) }
        defer { for text in texts { [text.host, text.user, text.password].forEach { free($0) } } }
        let raw = zip(servers, texts).map { server, text in
            var raw = WsIceServer()
            raw.struct_size = UInt32(MemoryLayout<WsIceServer>.size)
            raw.kind =
                switch server.kind {
                case .stun: Int32(WS_ICE_SERVER_STUN)
                case .turnUDP: Int32(WS_ICE_SERVER_TURN_UDP)
                case .turnTCP: Int32(WS_ICE_SERVER_TURN_TCP)
                case .turnTLS: Int32(WS_ICE_SERVER_TURN_TLS)
                }
            raw.host = UnsafePointer(text.host)
            raw.port = server.port
            raw.username = UnsafePointer(text.user)
            raw.password = UnsafePointer(text.password)
            return raw
        }
        return raw.withUnsafeBufferPointer { raw in
            let pointers = raw.indices.map { index in raw.baseAddress.map { $0 + index } }
            return pointers.withUnsafeBufferPointer { body($0.isEmpty ? nil : $0.baseAddress, $0.count) }
        }
    }

    /// The one place an account becomes a Core config: port 0 stays 0 (the Core's default applies).
    init(
        account: Phone.Account, toneHz: UInt32 = 0, messageTypes: [String] = ["text/plain"],
        bridge: OpaquePointer? = nil, endToEnd: EndToEnd? = nil
    ) {
        let transport: Transport
        switch account.transport {
        case .udp: transport = .udp
        case .tcp: transport = .tcp
        case .tls: transport = .tls
        }
        self.init(
            user: account.user, password: account.password, domain: account.domain, port: account.port,
            transport: transport, outboundProxy: account.outboundProxy, caFile: account.caFile,
            mediaEncryption: account.mediaEncryption, keyExchange: account.keyExchange, ice: account.ice,
            iceServers: account.iceServers, followsNetworkChanges: account.followsNetworkChanges, toneHz: toneHz,
            messageTypes: messageTypes, e2eKey: endToEnd?.key, e2eState: endToEnd?.state, bridge: bridge)
    }
}

extension Phone.ICEServer {
    /// A C string ends at a NUL, so the Core would take only what is before it.
    fileprivate var hasNUL: Bool { [host, user, password].contains { $0.utf8.contains(0) } }
}

enum CoreAudioInput: Int32, Sendable {
    /// The audio given to `ws_phone_push_audio`.
    case feed = 0
    /// A 440 Hz tone.
    case tone = 1
    case silence = 2
}

enum CoreVideoInput: Int32, Sendable {
    /// The pictures given to `ws_phone_push_video`.
    case feed = 0
    /// The Core's synthetic camera.
    case synthetic = 1
}

/// One decoded picture handed to `onVideo`; it owns a retained `WsFrame` (the callback's own
/// frame is valid only until it returns) and releases it in `deinit`.
final class CoreFrame: CorePicture, @unchecked Sendable {
    private let frame: OpaquePointer

    init?(retaining borrowed: OpaquePointer) {
        guard let kept = ws_frame_retain(borrowed) else { return nil }
        frame = kept
    }

    deinit { ws_frame_release(frame) }

    var width: Int { Int(ws_frame_width(frame)) }
    var height: Int { Int(ws_frame_height(frame)) }

    /// Writes the picture, as the Core's own conversion makes it, into a bi-planar NV12 pixel buffer
    /// of the same size. The Core writes Y rows then UV rows of one stride, so the planes go through a
    /// scratch copy of tight rows and are moved row by row (a pixel buffer's planes have strides of
    /// their own). False when the buffer is not NV12 of this size or the Core refuses.
    func copyNV12(into buffer: CVPixelBuffer) -> Bool {
        let width = width, height = height
        guard width > 0, height > 0, width % 2 == 0, height % 2 == 0,
            CVPixelBufferGetPlaneCount(buffer) == 2,
            CVPixelBufferGetWidth(buffer) == width, CVPixelBufferGetHeight(buffer) == height
        else { return false }
        var scratch = [UInt8](repeating: 0, count: width * height * 3 / 2)
        let status = scratch.withUnsafeMutableBufferPointer { out in
            ws_frame_copy(frame, Int32(WS_PIXEL_NV12), out.baseAddress, out.count, width)
        }
        guard status == WS_OK, CVPixelBufferLockBaseAddress(buffer, []) == kCVReturnSuccess else { return false }
        defer { CVPixelBufferUnlockBaseAddress(buffer, []) }
        var source = 0
        for plane in 0..<2 {
            guard let base = CVPixelBufferGetBaseAddressOfPlane(buffer, plane) else { return false }
            let stride = CVPixelBufferGetBytesPerRowOfPlane(buffer, plane)
            let rows = plane == 0 ? height : height / 2
            guard stride >= width else { return false }
            scratch.withUnsafeBytes { bytes in
                for row in 0..<rows {
                    memcpy(base + row * stride, bytes.baseAddress! + source + row * width, width)
                }
            }
            source += rows * width
        }
        return true
    }
}

typealias CoreAudioHandler = @Sendable (_ call: UInt64, _ samples: [Int16], _ sampleRate: UInt32) -> Void
typealias CoreVideoHandler = @Sendable (_ call: UInt64, _ frame: CoreFrame) -> Void

/// What a phone's one ordered queue holds: the Core's events of the phone and the Bridge's modes of its leg, in the
/// order the native callbacks appended them.
enum CoreInput: Sendable {
    case event(CoreEvent)
    case mode(LegMode)
}

extension AsyncStream where Element == CoreInput {
    /// Only the events of the queue (a view for a reader that wants nothing else; read the queue once, by one reader).
    var eventsOnly: AsyncStream<CoreEvent> {
        AsyncStream<CoreEvent> { continuation in
            let task = Task {
                for await input in self { if case .event(let event) = input { continuation.yield(event) } }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }
}

protocol CoreBridging: AnyObject, Sendable {
    var events: AsyncStream<CoreEvent> { get }
    /// The phone's events and its leg's modes in one queue, in the order the Core's callbacks gave them; the phone
    /// reads it once, on the main actor. A core with no Bridge has events only.
    var inputs: AsyncStream<CoreInput> { get }
    /// Where the Bridge's new mode of this phone's leg goes: a closure that only appends to `inputs` and returns, and holds
    /// nothing of the Core, so that calling it on a Core thread can never release the last reference to the phone.
    var modeSink: @Sendable (LegMode) -> Void { get }
    /// The Core's `WsPhone*` as a number, the name a Bridge knows the phone by; 0 for a fake or a stopped phone.
    var phoneKey: UInt { get }
    /// Runs `body` with the phone's key while the Core's phone cannot be freed: the check that the phone is alive and
    /// `body` are one step against `stop`. `.stopped` when the phone has been, or is being, stopped. A fake with no
    /// Core phone runs `body` with its `phoneKey`.
    func withPhoneKey<T>(_ body: (UInt) -> T) throws(PhoneError) -> T
    var onAudio: CoreAudioHandler? { get set }
    var onVideo: CoreVideoHandler? { get set }
    func dial(_ target: String, video: Bool) throws(PhoneError) -> UInt64
    func answer(call: UInt64, video: Bool) throws(PhoneError)
    func decline(call: UInt64) throws(PhoneError)
    func hangUp(call: UInt64) throws(PhoneError)
    func hold(call: UInt64) throws(PhoneError)
    func resume(call: UInt64) throws(PhoneError)
    func sendDTMF(call: UInt64, digits: String) throws(PhoneError)
    func setMuted(_ muted: Bool) throws(PhoneError)
    func setCameraEnabled(_ enabled: Bool) throws(PhoneError)
    /// Replaces the ICE servers for the calls that begin from now on; an error changes nothing.
    func setICEServers(_ servers: [Phone.ICEServer]) throws(PhoneError)
    func setInputs(audio: CoreAudioInput, video: CoreVideoInput)
    func pushAudio(_ buffer: AVAudioPCMBuffer) throws(PhoneError)
    func pushVideo(_ pixelBuffer: CVPixelBuffer, rotation: Int) throws(PhoneError)
    func stats(call: UInt64) async -> CallStats?
    /// Sends a message and returns its id; the outcome comes as an event. The Core does not wait for the network.
    func sendMessage(target: String, contentType: String, body: Data) throws(PhoneError) -> UInt64
    /// Sends an encrypted text and returns its id; the outcome comes as an event. Waits for the app's save closure, so call it
    /// off the main actor.
    func e2eSendText(to peer: String, text: String) throws(PhoneError) -> UInt64
    /// Accepts or rejects the identity a key change named. Waits for the app's save closure, so call it off the main actor.
    func e2eAccept(peer: String, safetyNumber: String) throws(PhoneError)
    func e2eReject(peer: String, safetyNumber: String) throws(PhoneError)
    /// The safety number with the identity trusted for `peer`. Waits for a running or queued save closure.
    func e2eSafetyNumber(for peer: String) throws(PhoneError) -> String
    /// The state now, sealed with the key of the start. Waits for a running or queued save closure.
    /// `startingCapacity`: the size of the first buffer offered to the Core, which asks for more when it is too small.
    func e2eExport(startingCapacity: Int) throws(PhoneError) -> Data
    func stop() async
}

extension CoreBridging {
    var phoneKey: UInt { 0 }

    /// A core that keeps no queue of its own: its events, and no modes.
    var inputs: AsyncStream<CoreInput> {
        let events = events
        return AsyncStream { continuation in
            let task = Task {
                for await event in events { continuation.yield(.event(event)) }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    var modeSink: @Sendable (LegMode) -> Void { { _ in } }

    func withPhoneKey<T>(_ body: (UInt) -> T) throws(PhoneError) -> T { body(phoneKey) }

    func answer(call: UInt64) throws(PhoneError) { try answer(call: call, video: true) }

    func setICEServers(_ servers: [Phone.ICEServer]) throws(PhoneError) { throw .unsupported }

    /// A core that takes no captured media (a test's fake) refuses it.
    func pushAudio(_ buffer: AVAudioPCMBuffer) throws(PhoneError) { throw .unsupported }
    func pushVideo(_ pixelBuffer: CVPixelBuffer, rotation: Int) throws(PhoneError) { throw .unsupported }

    func sendMessage(target: String, contentType: String, body: Data) throws(PhoneError) -> UInt64 {
        throw .unsupported
    }

    func e2eSendText(to peer: String, text: String) throws(PhoneError) -> UInt64 { throw .unsupported }
    func e2eAccept(peer: String, safetyNumber: String) throws(PhoneError) { throw .unsupported }
    func e2eReject(peer: String, safetyNumber: String) throws(PhoneError) { throw .unsupported }
    func e2eSafetyNumber(for peer: String) throws(PhoneError) -> String { throw .unsupported }
    func e2eExport(startingCapacity: Int) throws(PhoneError) -> Data { throw .unsupported }

    func e2eExport() throws(PhoneError) -> Data { try e2eExport(startingCapacity: 8192) }
}

/// Stops what a dropped object left running, off the thread that dropped it. A deinit can run on a Core callback thread
/// (an app's handler held the last reference), where the Core refuses `ws_phone_stop` and `ws_bridge_stop`
/// (`WS_ERR_IN_CALLBACK`), so they are never called from a deinit: `body` runs on a queue, and again after a growing
/// pause for as long as it answers false (a Bridge refuses to stop while a phone of it still runs, so it waits for the
/// phones, which stop first when nothing else holds them).
enum BackgroundStop {
    /// `key` names what is stopped (its pointer); a test host can ask whether the stop has returned OK.
    static func run(key: UInt, _ body: @escaping @Sendable () -> Bool) {
        DispatchQueue.global().async { attempt({ body() ? { finished(key); return true }() : false }, pause: 0.02) }
    }

    private static let record = FinishedStops()

    private final class FinishedStops: @unchecked Sendable {
        private let lock = NSLock()
        private var keys: Set<UInt> = []
        func add(_ key: UInt) { lock.withLock { _ = keys.insert(key) } }
        func has(_ key: UInt) -> Bool { lock.withLock { keys.contains(key) } }
        func remove(_ key: UInt) { lock.withLock { _ = keys.remove(key) } }
    }

    private static func finished(_ key: UInt) { if DeviceHooks.guardIsOn { record.add(key) } }

    /// For the tests: forget an earlier stop of this pointer (a new phone may be given the same address).
    static func forget(_ key: UInt) { record.remove(key) }

    /// For the tests: the background stop of the object with this pointer has returned OK (only in a test host).
    static func hasFinished(_ key: UInt) -> Bool { record.has(key) }

    private static func attempt(_ body: @escaping @Sendable () -> Bool, pause: Double) {
        if body() { return }
        DispatchQueue.global().asyncAfter(deadline: .now() + pause) { attempt(body, pause: min(pause * 2, 1)) }
    }
}

/// A native pointer that is handed to another thread to be stopped there.
struct HandOver: @unchecked Sendable {
    let pointer: OpaquePointer
}

/// A native handle that commands use while it is alive, counted instead of locked: a command does not hold a lock
/// while it runs, so a callback (which the handle's stop waits for) can run a command without waiting for the stop.
/// `close` takes the handle from new commands (they are refused) and waits for those running; it is for the thread
/// that stops the handle, never for a callback.
final class Gate<Handle>: @unchecked Sendable {
    private let condition = NSCondition()
    private var handle: Handle?
    private var running = 0

    init(_ handle: Handle?) { self.handle = handle }

    /// The handle, or nil once closed.
    var current: Handle? { condition.withLock { handle } }

    /// Runs `body` with the handle, counted as running; nil (and `body` not run) once the handle is closed.
    func run<T>(_ body: (Handle) -> T) -> T? {
        condition.lock()
        guard let handle else {
            condition.unlock()
            return nil
        }
        running += 1
        condition.unlock()
        defer {
            condition.lock()
            running -= 1
            if running == 0 { condition.broadcast() }
            condition.unlock()
        }
        return body(handle)
    }

    /// Takes the handle away and returns it once no command is running; nil when it was already taken.
    func close() -> Handle? {
        condition.lock()
        defer { condition.unlock() }
        guard let taken = handle else { return nil }
        handle = nil
        while running > 0 { condition.wait() }
        return taken
    }

    /// Gives back a handle whose stop was refused: it is usable again.
    func reopen(_ restored: Handle) { condition.withLock { handle = restored } }
}

/// What the C callbacks reach. Core threads call into it; `lock` guards the handlers.
final class CallbackBox: @unchecked Sendable {
    private let lock = NSLock()
    private var audio: CoreAudioHandler?
    private var video: CoreVideoHandler?
    let continuation: AsyncStream<CoreInput>.Continuation
    /// The app's closure for the end-to-end state; runs on a Core thread, inside `on_event`.
    let save: (@Sendable (Data) -> Void)?

    init(continuation: AsyncStream<CoreInput>.Continuation, save: (@Sendable (Data) -> Void)? = nil) {
        self.continuation = continuation
        self.save = save
    }

    var onAudio: CoreAudioHandler? {
        get { lock.withLock { audio } }
        set { lock.withLock { audio = newValue } }
    }

    var onVideo: CoreVideoHandler? {
        get { lock.withLock { video } }
        set { lock.withLock { video = newValue } }
    }
}

/// One phone of the Core, over the C ABI. Callbacks run on the Core's threads: the event callback
/// copies the event into `events` and returns (the stream never blocks); the media handlers run on
/// the media threads and must not wait for anything, least of all for the events.
final class CoreBridge: CoreBridging, @unchecked Sendable {
    let inputs: AsyncStream<CoreInput>
    /// The events alone (for a reader without a `Phone`); the phone itself reads `inputs`.
    var events: AsyncStream<CoreEvent> { inputs.eventsOnly }

    private let box: CallbackBox
    private let context: Unmanaged<CallbackBox>
    /// The Core's phone. A command counts itself in it while it calls the Core and holds no lock, so `stop` waits for the
    /// commands running, never frees the phone under one, and a command from a callback does not wait for `stop`.
    private let gate: Gate<OpaquePointer>
    /// Tells the Core of the device's networks; nil: the account does not ask for it.
    private let follower: NetworkFollower?
    /// Guards `stopTask`; nothing that waits runs under it.
    private let lock = NSLock()
    private var stopTask: Task<Void, Never>?

    init(
        config: CoreConfig, save: (@Sendable (Data) -> Void)? = nil, networks: NetworkSource = systemNetworks
    ) throws(PhoneError) {
        guard ws_abi_version() == UInt32(WS_ABI_VERSION) else { throw .abiMismatch }

        var continuation: AsyncStream<CoreInput>.Continuation!
        inputs = AsyncStream(bufferingPolicy: .unbounded) { continuation = $0 }
        let box = CallbackBox(continuation: continuation, save: save)
        let context = Unmanaged.passRetained(box)

        var callbacks = WsCallbacks()
        callbacks.struct_size = UInt32(MemoryLayout<WsCallbacks>.size)
        callbacks.context = context.toOpaque()
        callbacks.on_event = { context, event in
            guard let context, let event else { return }
            let box = Unmanaged<CallbackBox>.fromOpaque(context).takeUnretainedValue()
            CoreBridge.dispatch(event, to: box)
        }
        callbacks.on_audio = { context, call, samples, count, rate in
            guard let context, let samples else { return }
            let box = Unmanaged<CallbackBox>.fromOpaque(context).takeUnretainedValue()
            guard let handler = box.onAudio else { return }
            handler(call, Array(UnsafeBufferPointer(start: samples, count: count)), rate)
        }
        callbacks.on_video = { context, call, frame in
            guard let context, let frame else { return }
            let box = Unmanaged<CallbackBox>.fromOpaque(context).takeUnretainedValue()
            guard let handler = box.onVideo, let kept = CoreFrame(retaining: frame) else { return }
            handler(call, kept)
        }

        // The list is one comma-separated string; an entry with a comma (or a NUL) would be read as two (or cut short).
        guard !config.messageTypes.contains(where: { $0.contains(",") || $0.utf8.contains(0) }) else {
            context.release()
            continuation.finish()
            throw .invalidArgument
        }
        let messageTypes = config.messageTypes.joined(separator: ",")
        // The key is exactly 32 bytes; a saved state that is empty has no bytes to point at (the Core would read it as none).
        if let key = config.e2eKey, key.count != 32 || config.e2eState?.isEmpty == true {
            context.release()
            continuation.finish()
            throw .invalidArgument
        }

        guard !config.iceServers.contains(where: \.hasNUL) else {
            context.release()
            continuation.finish()
            throw .invalidArgument
        }

        var phone: OpaquePointer?
        let status: WsStatus = config.user.withCString { user in
            config.password.withCString { password in
                config.domain.withCString { domain in
                    (config.outboundProxy ?? "").withCString { proxy in
                        (config.caFile ?? "").withCString { caFile in
                            Self.withBytes(config.e2eKey) { keyBytes, _ in
                            Self.withBytes(config.e2eState) { stateBytes, stateLength in
                            messageTypes.withCString { types in
                                var raw = WsPhoneConfig()
                                raw.struct_size = UInt32(MemoryLayout<WsPhoneConfig>.size)
                                switch config.transport {
                                case .udp: raw.transport = Int32(WS_TRANSPORT_UDP)
                                case .tcp: raw.transport = Int32(WS_TRANSPORT_TCP)
                                case .tls: raw.transport = Int32(WS_TRANSPORT_TLS)
                                }
                                raw.user = user
                                raw.password = password
                                raw.domain = domain
                                raw.port = config.port
                                raw.playback_rate = config.playbackRate
                                raw.outbound_proxy = proxy
                                raw.ca_file = caFile
                                raw.tone_hz = config.toneHz
                                raw.bridge = config.bridge
                                raw.message_types = types
                                raw.e2e_key = keyBytes
                                raw.e2e_state = stateBytes
                                raw.e2e_state_len = stateLength
                                (raw.media_encryption, raw.key_exchange) = config.encryption
                                raw.ice = config.iceValue
                                raw.network_changes = Int32(
                                    config.followsNetworkChanges ? WS_NETWORK_CHANGES_ON : WS_NETWORK_CHANGES_OFF)
                                return CoreConfig.withICEServers(config.iceServers) { servers, count in
                                    raw.ice_servers = servers
                                    raw.ice_server_count = count
                                    return ws_phone_start(&raw, &callbacks, &phone)
                                }
                            }
                            }
                            }
                        }
                    }
                }
            }
        }
        if let error = PhoneError(status: status) ?? (phone == nil ? .invalidArgument : nil) {
            context.release()
            continuation.finish()
            throw error
        }
        self.box = box
        self.context = context
        let gate = Gate(phone)
        self.gate = gate
        follower =
            config.followsNetworkChanges
            ? NetworkFollower(networks) { _ = gate.run { ws_phone_network_changed($0) } } : nil
    }

    deinit {
        // A phone dropped without `stop` is stopped in the background (never here: this may be a Core callback thread).
        // Its callback context and event queue are kept until the stop has returned OK, so nothing the Core calls back
        // into is freed under it.
        follower?.stop()
        if let taken = gate.close() {
            let phone = HandOver(pointer: taken)
            let context = context
            let box = box
            BackgroundStop.run(key: UInt(bitPattern: taken)) {
                guard ws_phone_stop(phone.pointer) == Int32(WS_OK) else { return false }
                context.release()
                box.continuation.finish()
                return true
            }
        }
    }

    var phoneKey: UInt {
        gate.current.map { UInt(bitPattern: $0) } ?? 0
    }

    var onAudio: CoreAudioHandler? {
        get { box.onAudio }
        set { box.onAudio = newValue }
    }

    var onVideo: CoreVideoHandler? {
        get { box.onVideo }
        set { box.onVideo = newValue }
    }

    /// `body` with the bytes of `data` and their count; NULL and 0 for nil.
    private static func withBytes<R>(_ data: Data?, _ body: (UnsafePointer<UInt8>?, Int) -> R) -> R {
        guard let data else { return body(nil, 0) }
        return data.withUnsafeBytes { body($0.bindMemory(to: UInt8.self).baseAddress, data.count) }
    }

    /// What the C `on_event` does with one event: copy it, hand a new end-to-end state to the app's `save`, then queue the
    /// copy. The Core sends nothing that depends on the state until this returns, so `save` runs first, here, on the Core's
    /// thread. An empty state is never saved (a blob that is empty would not start a phone).
    static func dispatch(_ event: UnsafePointer<WsEvent>, to box: CallbackBox) {
        let copy = CoreEvent(event.pointee)
        if copy.kind == .e2eStateChanged, let save = box.save, let state = copy.body, !state.isEmpty { save(state) }
        box.continuation.yield(.event(copy))
        if copy.kind == .stopped { box.continuation.finish() }
    }

    // MARK: Commands

    /// Runs one Core call on the live phone; `.stopped` once `stop` has taken it.
    private func command(_ body: (OpaquePointer) -> WsStatus) throws(PhoneError) {
        guard let status = gate.run(body) else { throw .stopped }
        if let error = PhoneError(status: status) { throw error }
    }

    var modeSink: @Sendable (LegMode) -> Void {
        let continuation = box.continuation
        return { continuation.yield(.mode($0)) }
    }

    func withPhoneKey<T>(_ body: (UInt) -> T) throws(PhoneError) -> T {
        guard let result = gate.run({ body(UInt(bitPattern: $0)) }) else { throw .stopped }
        return result
    }

    func dial(_ target: String, video: Bool) throws(PhoneError) -> UInt64 {
        var id: WsCallId = 0
        try command { ws_phone_dial($0, target, video, &id) }
        return id
    }

    func answer(call: UInt64, video: Bool) throws(PhoneError) {
        try command { ws_call_answer($0, call, video) }
    }

    func decline(call: UInt64) throws(PhoneError) { try command { ws_call_decline($0, call) } }
    func hangUp(call: UInt64) throws(PhoneError) { try command { ws_call_hang_up($0, call) } }
    func hold(call: UInt64) throws(PhoneError) { try command { ws_call_hold($0, call) } }
    func resume(call: UInt64) throws(PhoneError) { try command { ws_call_resume($0, call) } }

    func sendDTMF(call: UInt64, digits: String) throws(PhoneError) {
        try command { ws_call_send_dtmf($0, call, digits) }
    }

    func setMuted(_ muted: Bool) throws(PhoneError) { try command { ws_phone_set_muted($0, muted) } }

    func setCameraEnabled(_ enabled: Bool) throws(PhoneError) {
        try command { ws_phone_set_camera_enabled($0, enabled) }
    }

    func setICEServers(_ servers: [Phone.ICEServer]) throws(PhoneError) {
        guard !servers.contains(where: \.hasNUL) else { throw .invalidArgument }
        try command { phone in CoreConfig.withICEServers(servers) { ws_phone_set_ice_servers(phone, $0, $1) } }
    }

    func setInputs(audio: CoreAudioInput, video: CoreVideoInput) {
        // The numbers are the header's own, so a refusal means the phone has stopped: nothing to tell.
        try? command { ws_phone_set_inputs($0, audio.rawValue, video.rawValue) }
    }

    /// Captured audio straight to the Core: 16-bit samples, interleaved when stereo, at the buffer's own
    /// rate (8000, 16000, 44100 or 48000) and channel count (1 or 2); the Core mixes and resamples.
    /// Any other buffer is `.unsupported`.
    func pushAudio(_ buffer: AVAudioPCMBuffer) throws(PhoneError) {
        let format = buffer.format
        let channels = Int(format.channelCount)
        guard format.commonFormat == .pcmFormatInt16, let samples = buffer.int16ChannelData,
            channels == 1 || (channels == 2 && format.isInterleaved), format.sampleRate > 0
        else { throw .unsupported }
        let frames = Int(buffer.frameLength)
        guard frames > 0 else { return }
        let rate = UInt32(format.sampleRate.rounded())
        try command { ws_phone_push_audio($0, samples[0], frames, rate, UInt32(channels)) }
    }

    /// One captured picture straight to the Core: the buffer's own planes and strides, as BGRA or as
    /// NV12 (video or full range; the Core reads both as video range). Any other format is `.unsupported`.
    func pushVideo(_ pixelBuffer: CVPixelBuffer, rotation: Int) throws(PhoneError) {
        let format: Int32
        switch CVPixelBufferGetPixelFormatType(pixelBuffer) {
        case kCVPixelFormatType_32BGRA:
            format = Int32(WS_PIXEL_BGRA)
        case kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange:
            format = Int32(WS_PIXEL_NV12)
        default:
            throw .unsupported
        }
        guard CVPixelBufferLockBaseAddress(pixelBuffer, .readOnly) == kCVReturnSuccess else { throw .invalidArgument }
        defer { CVPixelBufferUnlockBaseAddress(pixelBuffer, .readOnly) }
        var picture = WsPicture()
        picture.struct_size = UInt32(MemoryLayout<WsPicture>.size)
        picture.format = format
        picture.width = UInt32(CVPixelBufferGetWidth(pixelBuffer))
        picture.height = UInt32(CVPixelBufferGetHeight(pixelBuffer))
        picture.rotation = Int32(rotation)
        if format == Int32(WS_PIXEL_BGRA) {
            guard CVPixelBufferGetPlaneCount(pixelBuffer) == 0,
                let base = CVPixelBufferGetBaseAddress(pixelBuffer)
            else { throw .invalidArgument }
            let first: UnsafePointer<UInt8>? = UnsafePointer(base.assumingMemoryBound(to: UInt8.self))
            picture.planes = (first, nil, nil)
            picture.strides = (CVPixelBufferGetBytesPerRow(pixelBuffer), 0, 0)
        } else {
            guard CVPixelBufferGetPlaneCount(pixelBuffer) == 2,
                let luma = CVPixelBufferGetBaseAddressOfPlane(pixelBuffer, 0),
                let chroma = CVPixelBufferGetBaseAddressOfPlane(pixelBuffer, 1)
            else { throw .invalidArgument }
            let first: UnsafePointer<UInt8>? = UnsafePointer(luma.assumingMemoryBound(to: UInt8.self))
            let second: UnsafePointer<UInt8>? = UnsafePointer(chroma.assumingMemoryBound(to: UInt8.self))
            picture.planes = (first, second, nil)
            picture.strides = (
                CVPixelBufferGetBytesPerRowOfPlane(pixelBuffer, 0), CVPixelBufferGetBytesPerRowOfPlane(pixelBuffer, 1), 0
            )
        }
        try command { ws_phone_push_video($0, &picture) }
    }

    func sendMessage(target: String, contentType: String, body: Data) throws(PhoneError) -> UInt64 {
        var id: UInt64 = 0
        try command { phone in
            body.withUnsafeBytes { bytes in
                ws_phone_send_message(
                    phone, target, contentType, bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count, &id)
            }
        }
        return id
    }

    func e2eSendText(to peer: String, text: String) throws(PhoneError) -> UInt64 {
        var id: UInt64 = 0
        try command { ws_e2e_send_text($0, peer, text, &id) }
        return id
    }

    func e2eAccept(peer: String, safetyNumber: String) throws(PhoneError) {
        try command { ws_e2e_accept_identity($0, peer, safetyNumber) }
    }

    func e2eReject(peer: String, safetyNumber: String) throws(PhoneError) {
        try command { ws_e2e_reject_identity($0, peer, safetyNumber) }
    }

    /// 60 digits and 11 spaces and a NUL are 72 bytes; the buffer has room to spare.
    func e2eSafetyNumber(for peer: String) throws(PhoneError) -> String {
        var buffer = [CChar](repeating: 0, count: 128)
        let size = buffer.count
        try command { ws_e2e_safety_number($0, peer, &buffer, size) }
        return String(decoding: buffer.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self)
    }

    /// The Core says how many bytes it needs when the buffer is too small; the state can grow between the two calls, so ask
    /// again with room to spare, a few times.
    func e2eExport(startingCapacity: Int) throws(PhoneError) -> Data {
        var capacity = max(startingCapacity, 1)
        for _ in 0..<8 {
            var buffer = [UInt8](repeating: 0, count: capacity)
            var size = capacity
            guard let status = gate.run({ ws_e2e_export($0, &buffer, &size) }) else { throw .stopped }
            if status == Int32(WS_OK) { return Data(buffer.prefix(size)) }
            guard status == Int32(WS_ERR_INVALID_ARGUMENT), size > capacity else {
                throw PhoneError(status: status) ?? .unsupported
            }
            capacity = size * 2
        }
        throw .invalidArgument
    }

    /// The counters of an answered call; nil for any refusal. `ws_call_stats` may wait a few
    /// milliseconds, so it runs on a queue of its own, not on the caller's executor.
    func stats(call: UInt64) async -> CallStats? {
        await withCheckedContinuation { (done: CheckedContinuation<CallStats?, Never>) in
            DispatchQueue.global().async {
                var raw = WsStats()
                raw.struct_size = UInt32(MemoryLayout<WsStats>.size)
                do {
                    try self.command { ws_call_stats($0, call, &raw) }
                    done.resume(returning: CallStats(raw))
                } catch {
                    done.resume(returning: nil)
                }
            }
        }
    }

    // MARK: Stop

    /// Hangs up, unregisters and frees the Core's phone; `events` ends after the stopped event.
    /// The blocking `ws_phone_stop` runs on a global queue, never on the caller's executor. A second
    /// call (also at the same time) waits for the first one's end.
    func stop() async {
        follower?.stop()
        let task: Task<Void, Never> = lock.withLock {
            if let stopTask { return stopTask }
            let task = Task { await self.blockingStop() }
            stopTask = task
            return task
        }
        await task.value
    }

    private func blockingStop() async {
        await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
            DispatchQueue.global().async {
                // Closing the gate waits for the commands running; the blocking ws_phone_stop runs outside any lock.
                let taken = self.gate.close()
                if let taken {
                    ws_phone_stop(taken)
                    // No callback arrives after ws_phone_stop returns.
                    self.context.release()
                    self.box.continuation.finish()
                }
                done.resume()
            }
        }
    }
}
