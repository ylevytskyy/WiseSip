import AVFoundation
import CoreVideo
import Foundation

/// Where the Core's media goes. Media threads call into it, so it never waits for the main actor or the events:
/// a lock guards its tables, a picture is handed to the call's stream (newest wins) and a buffer of samples to
/// the speaker and to `Phone.onAudio`, all on the thread that brought them.
final class MediaRouter: @unchecked Sendable {
    private let lock = NSLock()
    private var videoSinks: [UInt64: VideoFanOut] = [:]
    private var speaker: (@Sendable ([Int16]) -> Void)?
    private var audioHandler: (@Sendable (AVAudioPCMBuffer) -> Void)?
    private var formats: [UInt32: AVAudioFormat] = [:]

    var onAudio: (@Sendable (AVAudioPCMBuffer) -> Void)? {
        get { lock.withLock { audioHandler } }
        set { lock.withLock { audioHandler = newValue } }
    }

    func setSpeaker(_ play: (@Sendable ([Int16]) -> Void)?) { lock.withLock { speaker = play } }

    func add(call: UInt64, sink: VideoFanOut) {
        lock.withLock { videoSinks[call] = sink }
    }

    func remove(call: UInt64) { lock.withLock { videoSinks[call] = nil } }

    /// The Core's `onVideo`: the frame is already retained, so the stream may keep it.
    func video(call: UInt64, frame: CoreFrame) {
        let sink = lock.withLock { videoSinks[call] }
        sink?.yield(VideoFrame(core: frame))
    }

    /// The Core's `onAudio`: mono 16-bit at `rate`.
    func audio(call: UInt64, samples: [Int16], rate: UInt32) {
        let (play, handler) = lock.withLock { (speaker, audioHandler) }
        play?(samples)
        guard let handler, let buffer = makeBuffer(samples, rate: rate) else { return }
        handler(buffer)
    }

    private func makeBuffer(_ samples: [Int16], rate: UInt32) -> AVAudioPCMBuffer? {
        let format: AVAudioFormat? = lock.withLock {
            if let known = formats[rate] { return known }
            let made = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: Double(rate), channels: 1, interleaved: true)
            formats[rate] = made
            return made
        }
        guard let format, let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(samples.count)),
            let data = buffer.int16ChannelData
        else { return nil }
        buffer.frameLength = AVAudioFrameCount(samples.count)
        samples.withUnsafeBufferPointer { data[0].update(from: $0.baseAddress!, count: samples.count) }
        return buffer
    }
}

/// The devices a controller runs, made when the controller is. `.system` is the real microphone, speaker and
/// camera; a test passes fakes.
struct MediaDrivers {
    var audio: @Sendable () -> any AudioDriving
    var camera: @Sendable () -> any CameraDriving
    /// The owner of the audio session, shared by every controller (nil: none is touched, as on macOS), and where the
    /// session's interruptions and route changes are posted (iOS).
    var session: SessionOwner? = nil
    var notifications: NotificationCenter = .default

    #if os(iOS)
    static let realSystem = MediaDrivers(
        audio: { AudioIO(rate: 48000) }, camera: { CameraCapture() }, session: .system)
    #else
    static let realSystem = MediaDrivers(audio: { AudioIO(rate: 48000) }, camera: { CameraCapture() })
    #endif
    private static let silent = MediaDrivers(audio: { SilentAudio() }, camera: { SilentCamera() })

    /// The real devices; silent ones when a test asked for them (`DeviceHooks`).
    static var system: MediaDrivers { DeviceHooks.silent ? silent : realSystem }
}

/// Starts and stops the devices of one phone as its call changes.
/// `.automatic`: the microphone and the speaker while a call is active, the camera while that call has video and
/// the camera is enabled. `.synthetic`: the speaker only (the Core makes the tone and the pictures). `.custom`:
/// nothing. A refused permission leaves the call up: without the microphone the speaker still plays, without
/// the camera nothing is sent. Starting a device is asynchronous (it may ask the user), so each device has a
/// `Runner` that settles a start that ends after its call has.
@MainActor package final class MediaController {
    /// The session of the running camera (nil when none runs), for a preview.
    var onCameraSession: (@MainActor (AVCaptureSession?) -> Void)?

    private var audio: Runner?
    private var camera: Runner?
    private var cameraDevice: (any CameraDriving)?
    private var cameraPosition = CameraPosition.front
    private var appliedPosition = CameraPosition.front
    private var wasLive = false
    private var wasPending = false
    /// The audio session of a call (nil without a device audio or without `MediaDrivers.session`).
    private(set) var audioSession: AudioSessionController?
    /// CallKit owns the session: the audio device waits for its activation (`audioSessionActive`).
    private var externalSession = false
    private var sessionActive = false
    /// The provider that tells of the system's activations, numbered: one that was replaced ends nothing of its successor.
    private var attachment = 0
    /// That provider tells nothing more, but a call still has its audio: both end with the call.
    private var detached = false
    private nonisolated let audioGate = DeviceGate(), cameraGate = DeviceGate()

    init(mode: MediaOptions, core: any CoreBridging, router: MediaRouter, drivers: MediaDrivers = .system) {
        guard mode != .custom else { return }
        // The sinks, which a running device keeps, hold the core weakly: the core keeps the router, which keeps the speaker's
        // device, so a strong core would never be freed.
        let speaker = drivers.audio()
        audio = Self.audioRunner(
            speaker, microphone: mode == .automatic, gate: audioGate,
            taker: { [weak core] in
                guard let core else { return nil }
                return { _ = try? core.pushAudio($0) }
            },
            opening: { router.setSpeaker { speaker.play($0) } }, failed: { router.setSpeaker(nil) },
            started: { router.setSpeaker { speaker.play($0) } }, stopped: { router.setSpeaker(nil) })
        if let session = drivers.session, let audio {
            audioSession = AudioSessionController(
                owner: session, notifications: drivers.notifications, audio: AudioControl(audio))
        }
        guard mode == .automatic else { return }
        let device = drivers.camera()
        cameraDevice = device
        camera = Runner(
            gate: cameraGate,
            // The position is set first, and the runner looks at its owner and its epoch again before the device is started.
            prepare: { [weak self] in if let self { await self.applyCameraPosition() } },
            start: Self.cameraStart(device, gate: cameraGate) { [weak core] in
                guard let core else { return nil }
                return { _ = try? core.pushVideo($0, rotation: $1) }
            },
            stop: { device.stop() },
            started: { [weak self] in
                // A position set after the start returned and before the runner knows it runs reaches no device.
                if let self { Task { await self.applyCameraPosition() } }
                self?.onCameraSession?(device.session)
            },
            stopped: { [weak self] in self?.onCameraSession?(nil) })
    }

    /// The runner of an audio device: it starts the microphone and the speaker, or the speaker alone when the
    /// microphone is refused (silence goes out; the remote is still heard). For each buffer `taker` gives what pushes it
    /// (nil: nobody has it). What that holds (the core) is let go only after the gate's lock: it may be the last
    /// reference, and what goes with it may be anything, also something that closes this gate. Shared with `BridgeMedia`.
    static func audioRunner(
        _ device: any AudioDriving, microphone: Bool, gate: DeviceGate, taker: @escaping @Sendable () -> MicrophoneSink?,
        opening: @escaping @Sendable () -> Void, failed: @escaping @Sendable () -> Void, started: @escaping @MainActor () -> Void, stopped: @escaping @MainActor () -> Void
    ) -> Runner {
        Runner(
            gate: gate,
            start: {
                // The speaker takes the Core's audio from the first start on: the device queues it, and the runner
                // learns that the device runs only one actor hop after the device does.
                opening()
                let run = gate.run
                let sink: MicrophoneSink = { buffer in
                    guard let take = taker() else { return }
                    withExtendedLifetime(take) { gate.pass(run) { take(buffer) } }
                }
                do {
                    try await device.start(microphone: microphone, into: sink)
                    return true
                } catch AudioIOError.microphoneAccessDenied {
                    do {
                        try await device.start(microphone: false, into: sink)
                        return true
                    } catch {
                        failed()
                        return false
                    }
                } catch {
                    failed()
                    return false
                }
            },
            stop: { device.stop() }, started: started, stopped: stopped)
    }

    /// What starts a camera: the pictures of each run go through the gate to what `taker` gives for them, as in
    /// `audioRunner`. Shared with `BridgeMedia`.
    static func cameraStart(
        _ device: any CameraDriving, gate: DeviceGate, taker: @escaping @Sendable () -> FrameSink?
    ) -> @Sendable () async -> Bool {
        {
            let run = gate.run
            do {
                try await device.start(into: { buffer, rotation in
                    guard let take = taker() else { return }
                    withExtendedLifetime(take) { gate.pass(run) { take(buffer, rotation) } }
                })
                return true
            } catch { return false }
        }
    }

    /// `liveCall` is the id of the call that is active, if any.
    /// `speaker` is where the sound goes when a call becomes active (iOS).
    /// `callPending`: a call exists that is not over (ringing, dialling or active); its audio session is
    /// configured before it is active.
    func update(liveCall: UInt64?, video: Bool, cameraEnabled: Bool, speaker: Bool = false, callPending: Bool = false) {
        let live = liveCall != nil
        let pending = live || callPending
        if live && !wasLive {
            audioSession?.callBecameActive(video: video, speaker: speaker)
        } else if pending {
            audioSession?.prepare(video: video)
        }
        audio?.want(live && (!externalSession || sessionActive))
        camera?.want(live && video && cameraEnabled)
        if (!live && wasLive) || (!pending && wasPending) {
            audioSession?.callEnded()  // the session is deactivated only when the audio has stopped
            if pending { audioSession?.prepare(video: video) }
        }
        if !live, detached { systemReset() }
        wasLive = live
        wasPending = pending
    }

    func stopAll() {
        update(liveCall: nil, video: false, cameraEnabled: false)
    }

    /// The phone has gone, on any thread: nothing its devices deliver is taken from now on. `close` follows.
    nonisolated func ownerGone() {
        audioGate.ownerGone()
        cameraGate.ownerGone()
    }

    /// The phone has gone: its devices close and its uses of the session end, also when something keeps this controller
    /// (a camera that hangs).
    func close() {
        stopAll()
        audioSession?.endSystemUse()
    }

    func setSpeaker(_ on: Bool) { audioSession?.setSpeaker(on) }

    /// CallKit owns the audio session: it is configured and never activated here. Returns the number of the provider that
    /// tells of the activations from now on (an earlier one is over, as with `systemDetached`).
    @discardableResult package func useExternalAudioSession() -> Int {
        guard let audioSession else { return 0 }
        systemDetached(attachment)
        audioSession.ownsActivation = false
        externalSession = true
        attachment += 1
        return attachment
    }

    /// CallKit's provider was reset: whatever it had activated, its use ends, and the audio stops until the system activates
    /// the session again. It may not have deactivated it, so nothing is taken as deactivated.
    package func systemReset() {
        detached = false
        sessionActive = false
        audio?.want(false)
        audioSession?.endSystemUse()
    }

    /// The provider with this number tells nothing more (it shows another phone's calls, or has gone). Its use ends at once,
    /// or with the call that is up, whose audio is not cut.
    package func systemDetached(_ attachment: Int) {
        guard externalSession, attachment == self.attachment else { return }
        if wasLive, sessionActive { detached = true } else { systemReset() }
    }

    /// CallKit activated (or deactivated) the audio session.
    package func audioSessionActive(_ on: Bool) {
        detached = false
        sessionActive = on
        audioSession?.systemActivation(on)
        audio?.want(wasLive && on)
    }

    /// The camera that captures from now on; a running capture switches device.
    func setCameraPosition(_ position: CameraPosition) {
        cameraPosition = position
        guard let camera, camera.isRunning else { return }
        Task { await applyCameraPosition() }
    }

    private func applyCameraPosition() async {
        guard let device = cameraDevice, appliedPosition != cameraPosition else { return }
        appliedPosition = cameraPosition
        try? await device.setPosition(cameraPosition)
    }

    /// One device. Each start and stop is counted once: a start that returns after the device was no longer
    /// wanted is stopped, a stop before the start has returned is left to it.
    ///
    /// The main actor never waits for a device: a close runs on the device's own serial executor (`DeviceExecutor`), the
    /// gate that its sinks pass (`DeviceGate`) is closed the moment the closing begins, and a later start of the same device
    /// waits for the close before it begins, however long that takes: while a close hangs, later calls are without that
    /// device.
    @MainActor final class Runner {
        private let prepare: (@Sendable () async -> Void)?
        private let start: @Sendable () async -> Bool
        private let stop: @Sendable () -> Void
        private let started: @MainActor () -> Void
        private let stopped: @MainActor () -> Void
        private let gate: DeviceGate
        let executor = DeviceExecutor()
        private var wanted = false
        private var running = false
        private var paused = false
        var isRunning: Bool { running }
        private var epoch = 0
        private var previous: Task<Void, Never>?

        init(
            gate: DeviceGate = DeviceGate(), prepare: (@Sendable () async -> Void)? = nil,
            start: @escaping @Sendable () async -> Bool, stop: @escaping @Sendable () -> Void,
            started: @escaping @MainActor () -> Void, stopped: @escaping @MainActor () -> Void
        ) {
            self.gate = gate
            self.prepare = prepare
            self.start = start
            self.stop = stop
            self.started = started
            self.stopped = stopped
        }

        deinit {
            // The owners stop their runners before they go; this is the last resort: no device is left on without an owner.
            gate.ownerGone()
            if running { executor.close(stop) }
        }

        /// Begins closing the device: what it delivers is not taken from now on, and its stop runs on its executor.
        private func close() {
            gate.close()
            executor.close(stop)
        }

        func want(_ next: Bool) {
            guard next != wanted else { return }
            wanted = next
            epoch += 1
            if next {
                launch()
            } else {
                let had = running || paused
                paused = false
                gate.close()  // also while a start is under way: its device is stopped when the start returns
                if running {
                    running = false
                    close()
                }
                if had { stopped() }
            }
        }

        /// The device stops while it stays wanted (an interruption); `resume` starts it again.
        func pause() {
            guard wanted, !paused else { return }
            paused = true
            epoch += 1
            gate.close()
            if running {
                running = false
                close()
            }
        }

        func resume() {
            guard paused else { return }
            paused = false
            epoch += 1
            if wanted { launch() }
        }

        private func launch() {
            let mine = epoch
            let before = previous
            let prepare = self.prepare
            let gate = self.gate
            // The gate opens where the start returns, not on the main actor: however busy that is, what the device captures
            // from then on is taken.
            let start: @Sendable () async -> Bool = { [start] in
                guard await start() else { return false }
                gate.open()
                return true
            }
            let executor = self.executor
            // The task keeps what stops the device, not the runner: a start that returns after its owner has gone (the
            // `Accounts` was dropped, or stopped) or after it was cancelled must still be stopped.
            let stop = self.stop
            previous = Task { [weak self] in
                await before?.value
                // A start that waited its turn is made only if its owner is still here and still wants this start:
                // otherwise the device would be opened just to be closed.
                // Nothing of the runner is held across `start()`: a start under way must not keep its owner alive, or an
                // owner that goes away during it would leave the device on (no one would stop it).
                guard self?.epoch == mine, !Task.isCancelled else { return }
                if let prepare {
                    await prepare()
                    // What `prepare` waited for may have been the owner's last moment: look again before opening anything.
                    guard self?.epoch == mine, !Task.isCancelled else { return }
                }
                // The same device is started again only after its close has finished, however long that takes.
                await executor.waitUntilIdle()
                guard self?.epoch == mine, !Task.isCancelled else { return }
                executor.begin()
                gate.begin()
                guard await start() else {
                    gate.close()
                    executor.failed()
                    return
                }
                guard let self, epoch == mine, !Task.isCancelled else {
                    gate.close()
                    executor.close(stop)
                    return
                }
                running = true
                started()
            }
        }
    }
}
