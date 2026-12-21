import AVFoundation
import Foundation

/// The phones that get each picture of the one camera: only those with an active video call whose camera is on and that
/// is not held (R14), so that no picture waits in an idle phone's slot for its next call (R15). `Accounts` sets who may
/// have pictures, and for which call, at every change (a call's start or end, a switch, a hold, a remove, the stop).
///
/// Who may have a picture is settled when it arrives (`taker`, which waits for no push), and checked again for each
/// phone when the picture is pushed to it, after every wait, in one step with the push. A phone that was taken out
/// meanwhile does not get it, also if it is back in with another call, and neither does one that came in meanwhile.
final class PictureSinks: @unchecked Sendable {
    /// Held while a picture is checked and pushed and while that changes, so a change waits for at most the picture that
    /// is under way. Taken before `lock`, and after the camera's gate.
    private let pushing = NSLock()
    /// Guards the entries, and is held only to look at them or to change them.
    private let lock = NSLock()
    private struct Entry {
        weak var phone: Phone?
        /// The call whose pictures these are; nil: none.
        var call: UInt64?
        /// Which permission this is: each has a number of its own.
        var turn = 0
    }
    private var entries: [Entry] = []
    private var turns = 0

    /// The phones are held weakly: the camera's callback (which a driver keeps) must not keep them alive. A phone gets no
    /// picture until `allow` says so.
    func add(_ phone: Phone) { lock.withLock { entries.append(Entry(phone: phone)) } }

    /// No picture is pushed to `phone` after this returns.
    func remove(_ phone: Phone) {
        pushing.withLock { lock.withLock { entries.removeAll { $0.phone == nil || $0.phone === phone } } }
    }

    /// `phone` may be given the camera's pictures for `call` (nil: it may not). After this returns no picture is pushed to
    /// it that arrived before a change.
    func allow(_ phone: Phone, for call: UInt64?) {
        let changes = lock.withLock { entries.contains { $0.phone === phone && $0.call != call } }
        guard changes else { return }  // (only the main actor changes them)
        pushing.withLock {
            lock.withLock {
                for index in entries.indices where entries[index].phone === phone { change(index, to: call) }
            }
        }
    }

    /// Nobody gets a picture any more.
    func closeAll() { pushing.withLock { lock.withLock { for index in entries.indices { change(index, to: nil) } } } }

    private func change(_ index: Int, to call: UInt64?) {
        turns += 1
        entries[index].call = call
        entries[index].turn = turns
    }

    /// Called on the camera's thread as a picture arrives: what pushes it to those who may have it now; nil if nobody may.
    func taker() -> FrameSink? {
        let takers = lock.withLock {
            entries.compactMap { entry in entry.call == nil ? nil : entry.phone.map { (phone: $0, turn: entry.turn) } }
        }
        guard !takers.isEmpty else { return nil }
        return { [self] buffer, rotation in
            pushing.withLock {
                for taker in takers where mayStillTake(taker.turn) {
                    taker.phone.pushVideo(buffer, rotation: rotation)
                }
            }
        }
    }

    private func mayStillTake(_ turn: Int) -> Bool { lock.withLock { entries.contains { $0.turn == turn } } }
}

/// The one device audio of all accounts. The microphone goes to the Bridge (`pushAudio`) and the Bridge's audio
/// to the speaker (`play`), whichever phone has the call. The device runs while any call of any phone is active:
/// it starts with the first, is not restarted when another call takes the focus, and stops with the last.
/// `.automatic`: microphone and speaker, and one camera while an active call has video and its phone's camera is on
/// (its pictures go only to the phones with an active video call whose camera is on and that are not held: `PictureSinks`). `.synthetic`: the speaker only (the Core makes the tone and the pictures). `.custom`: nothing. A refused microphone leaves the speaker running.
@MainActor final class BridgeMedia {
    private var audio: MediaController.Runner?
    private var camera: MediaController.Runner?
    /// The session of the running camera (nil when none runs), for a preview.
    var onCameraSession: (@MainActor (AVCaptureSession?) -> Void)?
    private nonisolated let speaker = SpeakerBox()
    private var wasLive = false
    private nonisolated let audioGate = DeviceGate(), cameraGate = DeviceGate()
    /// The one audio session of all calls (nil without a device audio or without `MediaDrivers.session`).
    private(set) var audioSession: AudioSessionController?

    /// `pictures` gets every picture of the one camera (`.automatic` only).
    init(
        mode: MediaOptions, bridge: any BridgeBridging, drivers: MediaDrivers = .system,
        pictures: PictureSinks = PictureSinks()
    ) {
        guard mode != .custom else { return }
        let device = drivers.audio()
        let box = speaker
        let runner = MediaController.audioRunner(
            device, microphone: mode == .automatic, gate: audioGate,
            // A driver keeps this sink: it holds the Bridge weakly, so the device never keeps the Bridge (and its phones) alive.
            taker: { [weak bridge] in
                guard let bridge else { return nil }
                return { try? bridge.pushAudio($0) }
            },
            opening: { box.set { device.play($0) } }, failed: { box.set(nil) },
            started: { box.set { device.play($0) } }, stopped: { box.set(nil) })
        audio = runner
        if mode == .automatic {
            let device = drivers.camera()
            camera = MediaController.Runner(
                gate: cameraGate,
                start: MediaController.cameraStart(device, gate: cameraGate) { pictures.taker() },
                stop: { device.stop() },
                started: { [weak self] in self?.onCameraSession?(device.session) },
                stopped: { [weak self] in self?.onCameraSession?(nil) })
        }
        if let session = drivers.session {
            audioSession = AudioSessionController(
                owner: session, notifications: drivers.notifications, audio: AudioControl(runner))
        }
    }

    /// `activeCalls`: how many calls are active over all phones; `video`: one of them has video; `cameraWanted`: one
    /// of them has video and its phone's camera is on (the one camera runs exactly then).
    func update(activeCalls: Int, video: Bool, cameraWanted: Bool) {
        let live = activeCalls > 0
        if live && !wasLive {
            audioSession?.callBecameActive(video: video, speaker: video)
        } else if live {
            audioSession?.prepare(video: video)
        }
        audio?.want(live)
        camera?.want(live && cameraWanted)
        // The session is deactivated only when the audio has stopped.
        if !live && wasLive { audioSession?.callEnded() }
        wasLive = live
    }

    /// The `Accounts` has gone, on any thread: nothing its devices deliver is taken from now on. `stopAll` follows.
    nonisolated func ownerGone() {
        audioGate.ownerGone()
        cameraGate.ownerGone()
    }

    func stopAll() { update(activeCalls: 0, video: false, cameraWanted: false) }

    /// The Bridge's audio for the speaker; called on a Core thread.
    nonisolated func play(_ samples: [Int16]) { speaker.play(samples) }

    private final class SpeakerBox: @unchecked Sendable {
        private let lock = NSLock()
        private var current: (@Sendable ([Int16]) -> Void)?

        func set(_ play: (@Sendable ([Int16]) -> Void)?) { lock.withLock { current = play } }

        func play(_ samples: [Int16]) { lock.withLock { current }?(samples) }
    }
}
