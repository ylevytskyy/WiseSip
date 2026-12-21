import AVFoundation
import CWiseSip
import Foundation

/// The mode of a phone's leg in the Bridge (the header's `WS_LEG_*`).
enum LegMode: Int32, Sendable {
    case idle = 0
    case held = 1
    case `private` = 2
    case merged = 3
}

/// The Bridge's samples and the mode changes it reports; both arrive on a Core thread.
typealias BridgeAudioHandler = @Sendable (_ samples: [Int16], _ rate: UInt32) -> Void
typealias BridgeModeHandler = @Sendable (_ phone: UInt, _ mode: LegMode) -> Void

/// What the Core's Bridge does, as the SDK uses it; a test's fake conforms to it.
protocol BridgeBridging: AnyObject, Sendable {
    /// The Bridge's speaker: what the local user hears.
    var onAudio: BridgeAudioHandler? { get set }
    /// `phone` is the `phoneKey` of the leg.
    var onMode: BridgeModeHandler? { get set }
    /// Captured microphone audio, as `CoreBridging.pushAudio` takes it.
    func pushAudio(_ buffer: AVAudioPCMBuffer) throws(PhoneError)
    /// Routing commands name the phone's leg and the call: the Core checks the id against the leg's current call in the
    /// same step, so a call that has ended can never be meant as the phone's next call.
    func focus(_ phone: any CoreBridging, call: UInt64) throws(PhoneError)
    func hold(_ phone: any CoreBridging, call: UInt64) throws(PhoneError)
    func split(_ phone: any CoreBridging, call: UInt64) throws(PhoneError)
    /// `calls[i]` is a call of `phones[i]`.
    func merge(_ phones: [any CoreBridging], calls: [UInt64]) throws(PhoneError)
    /// `.wrongState` while a phone of this Bridge still runs; stop every phone first.
    func stop() async throws(PhoneError)
}

/// What the C callbacks reach. Core threads call into it; `lock` guards the handlers.
private final class BridgeCallbackBox: @unchecked Sendable {
    private let lock = NSLock()
    private var audio: BridgeAudioHandler?
    private var mode: BridgeModeHandler?

    var onAudio: BridgeAudioHandler? {
        get { lock.withLock { audio } }
        set { lock.withLock { audio = newValue } }
    }

    var onMode: BridgeModeHandler? {
        get { lock.withLock { mode } }
        set { lock.withLock { mode = newValue } }
    }
}

/// The Core's `WsBridge`: the audio hub of the phones that name it.
///
/// Start it before the phones (`CoreConfig.bridge`), stop every phone, then `stop` it.
final class BridgeCore: BridgeBridging, @unchecked Sendable {
    private let box = BridgeCallbackBox()
    private let context: Unmanaged<BridgeCallbackBox>
    /// The Core's Bridge. A command counts itself in it while it calls the Core and holds no lock, so `stop` waits for
    /// the commands running, never frees the Bridge under one, and a command from a callback (the speaker handler
    /// pushing audio) does not wait for `stop`, which waits for that callback. After a successful stop commands are
    /// `.stopped`; a refused stop gives the Bridge back.
    private let gate: Gate<OpaquePointer>

    /// `playbackRate` is the rate of `onAudio`: 8000, 16000 or 48000. `toneHz` non-zero: the microphone is that tone.
    init(playbackRate: UInt32 = 48000, toneHz: UInt32 = 0) throws(PhoneError) {
        guard ws_abi_version() == UInt32(WS_ABI_VERSION) else { throw .abiMismatch }
        let box = box
        let context = Unmanaged.passRetained(box)

        var callbacks = WsBridgeCallbacks()
        callbacks.struct_size = UInt32(MemoryLayout<WsBridgeCallbacks>.size)
        callbacks.context = context.toOpaque()
        callbacks.on_audio = { context, samples, count, rate in
            guard let context, let samples else { return }
            let box = Unmanaged<BridgeCallbackBox>.fromOpaque(context).takeUnretainedValue()
            guard let handler = box.onAudio else { return }
            handler(Array(UnsafeBufferPointer(start: samples, count: count)), rate)
        }
        callbacks.on_mode = { context, phone, mode in
            guard let context, let phone, let leg = LegMode(rawValue: mode) else { return }
            let box = Unmanaged<BridgeCallbackBox>.fromOpaque(context).takeUnretainedValue()
            box.onMode?(UInt(bitPattern: phone), leg)
        }

        var raw = WsBridgeConfig()
        raw.struct_size = UInt32(MemoryLayout<WsBridgeConfig>.size)
        raw.playback_rate = playbackRate
        raw.tone_hz = toneHz
        var started: OpaquePointer?
        let status = ws_bridge_start(&raw, &callbacks, &started)
        if let error = PhoneError(status: status) ?? (started == nil ? .invalidArgument : nil) {
            context.release()
            throw error
        }
        self.context = context
        self.gate = Gate(started)
    }

    deinit {
        // A Bridge dropped without `stop` is stopped in the background, after the phones that name it (it is refused
        // while one still runs, and tried again), never here: this may be a Core callback thread. Its callback context
        // is kept until the stop has returned OK.
        if let taken = gate.close() {
            let bridge = HandOver(pointer: taken)
            let context = context
            BackgroundStop.run(key: UInt(bitPattern: taken)) {
                guard ws_bridge_stop(bridge.pointer) == Int32(WS_OK) else { return false }
                context.release()
                return true
            }
        }
    }

    /// The `WsBridge*` for `CoreConfig.bridge`; nil after `stop`.
    var handle: OpaquePointer? { gate.current }

    var onAudio: BridgeAudioHandler? {
        get { box.onAudio }
        set { box.onAudio = newValue }
    }

    var onMode: BridgeModeHandler? {
        get { box.onMode }
        set { box.onMode = newValue }
    }

    private func command(_ body: (OpaquePointer) -> WsStatus) throws(PhoneError) {
        guard let status = gate.run(body) else { throw .stopped }
        if let error = PhoneError(status: status) { throw error }
    }

    /// A command on the legs `phones`: each phone counts itself in as running (see `Gate`) from reading its pointer
    /// to the end of `body`, so no phone is freed between the check and the Core's call (`.stopped` for one that is).
    /// Nothing is locked while the Core runs, so a phone named twice is no cycle, and the Core is given every entry
    /// (it counts a repeated leg once). Only `ws_phone_stop`, `ws_bridge_stop` and `ws_call_stats` are refused inside
    /// a callback (`WS_ERR_IN_CALLBACK`); these commands may run there, so they never wait for a stop.
    private func command(
        on phones: [any CoreBridging], _ body: (OpaquePointer, [OpaquePointer?]) -> WsStatus
    ) throws(PhoneError) {
        let answer: Result<WsStatus, PhoneError>? = gate.run { bridge in
            do throws(PhoneError) {
                return .success(try Self.holding(phones[...], []) { body(bridge, $0) })
            } catch { return .failure(error) }
        }
        guard let answer else { throw .stopped }
        if let error = PhoneError(status: try answer.get()) { throw error }
    }

    private static func holding(
        _ rest: ArraySlice<any CoreBridging>, _ pointers: [OpaquePointer?], _ body: ([OpaquePointer?]) -> WsStatus
    ) throws(PhoneError) -> WsStatus {
        guard let core = rest.first else { return body(pointers) }
        let answer: Result<WsStatus, PhoneError> = try core.withPhoneKey { key in
            guard let pointer = OpaquePointer(bitPattern: key) else { return .failure(.invalidArgument) }
            do throws(PhoneError) {
                return .success(try holding(rest.dropFirst(), pointers + [pointer], body))
            } catch { return .failure(error) }
        }
        return try answer.get()
    }

    func pushAudio(_ buffer: AVAudioPCMBuffer) throws(PhoneError) {
        let format = buffer.format
        let channels = Int(format.channelCount)
        guard format.commonFormat == .pcmFormatInt16, let samples = buffer.int16ChannelData,
            channels == 1 || (channels == 2 && format.isInterleaved), format.sampleRate > 0
        else { throw .unsupported }
        let frames = Int(buffer.frameLength)
        guard frames > 0 else { return }
        let rate = UInt32(format.sampleRate.rounded())
        try command { ws_bridge_push_audio($0, samples[0], frames, rate, UInt32(channels)) }
    }

    func focus(_ phone: any CoreBridging, call: UInt64) throws(PhoneError) {
        try command(on: [phone]) { bridge, phones in ws_bridge_focus_call(bridge, phones[0], call) }
    }

    func hold(_ phone: any CoreBridging, call: UInt64) throws(PhoneError) {
        try command(on: [phone]) { bridge, phones in ws_bridge_hold_call(bridge, phones[0], call) }
    }

    func split(_ phone: any CoreBridging, call: UInt64) throws(PhoneError) {
        try command(on: [phone]) { bridge, phones in ws_bridge_split_call(bridge, phones[0], call) }
    }

    func merge(_ phones: [any CoreBridging], calls: [UInt64]) throws(PhoneError) {
        guard phones.count == calls.count else { throw .invalidArgument }
        try command(on: phones) { bridge, list in
            list.withUnsafeBufferPointer { pointers in
                calls.withUnsafeBufferPointer { ids in ws_bridge_merge_calls(bridge, pointers.baseAddress, ids.baseAddress, ids.count) }
            }
        }
    }

    func stop() async throws(PhoneError) {
        // The blocking ws_bridge_stop runs off the caller's executor and under no lock: it waits for the callbacks
        // that run, and they may be running a command.
        let status: WsStatus = await withCheckedContinuation { done in
            DispatchQueue.global().async {
                guard let taken = self.gate.close() else { return done.resume(returning: Int32(WS_ERR_STOPPED)) }
                let status = ws_bridge_stop(taken)
                // A refusal leaves the Bridge running and usable; no callback arrives after a successful stop.
                if status == Int32(WS_OK) { self.context.release() } else { self.gate.reopen(taken) }
                done.resume(returning: status)
            }
        }
        if let error = PhoneError(status: status) { throw error }
    }
}
