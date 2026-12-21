import AVFoundation
import CoreVideo
import Foundation
import Testing

@testable import WiseSip

/// What a device delivers belongs to the run that captured it: it is taken only while that run is the device's newest, its
/// start has succeeded and its closing has not begun. Nothing is kept for later (R18: a command may come first). The fakes keep the sink of every run, so
/// that a test can deliver for each of them at any moment; a start or a stop is held open by the test, not by a time.

/// The items (a number each) that the Core or the Bridge was given.
private final class Taken: @unchecked Sendable {
    private let lock = NSLock()
    private var items: [Int] = []
    private var stall: (item: Int, reached: Bool)?
    func add(_ item: Int) {
        let stalls = lock.withLock { () -> Bool in
            guard stall?.item == item else { return false }
            stall?.reached = true
            return true
        }
        if stalls { for _ in 0..<4000 where lock.withLock({ stall != nil }) { usleep(1000) } }
        lock.withLock { items.append(item) }
    }
    var all: [Int] { lock.withLock { items } }

    /// The push of `item` stands still just before it is taken, as if its thread had lost the processor, until `goOn`.
    func stall(at item: Int) { lock.withLock { stall = (item, false) } }
    var isStalled: Bool { lock.withLock { stall?.reached == true } }
    func goOn() { lock.withLock { stall = nil } }

    /// Ends the stall when `item` has been taken (too early), or else after `milliseconds`, also while the main actor waits.
    func goOn(when item: Int, orAfter milliseconds: Int) {
        Thread {
            for _ in 0..<milliseconds where !self.all.contains(item) { usleep(1000) }
            self.goOn()
        }.start()
    }
}

private func sound(_ number: Int) -> AVAudioPCMBuffer {
    let format = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 48000, channels: 1, interleaved: true)!
    let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 960)!
    buffer.frameLength = AVAudioFrameCount(number)
    return buffer
}

private func picture() -> CVPixelBuffer {
    var buffer: CVPixelBuffer?
    CVPixelBufferCreate(nil, 16, 16, kCVPixelFormatType_32BGRA, nil, &buffer)
    return buffer!
}

/// A fake microphone or camera: both are held, refused and delivered for in the same way.
private final class Device: AudioDriving, CameraDriving, @unchecked Sendable {
    private struct Refused: Error {}
    private let lock = NSLock()
    private var sinks: [@Sendable (Int) -> Void] = []
    private var held = (start: false, stop: false), refuses = false
    private var counts = (returned: 0, stops: 0, stopped: 0)
    var session: AVCaptureSession? { nil }

    func holdStart(_ on: Bool) { lock.withLock { held.start = on } }
    func holdStop(_ on: Bool) { lock.withLock { held.stop = on } }
    func refuseStarts(_ on: Bool) { lock.withLock { refuses = on } }
    /// How many starts were called, how many returned, how many stops were called and how many returned.
    var starts: Int { lock.withLock { sinks.count } }
    var returned: Int { lock.withLock { counts.returned } }
    var stops: Int { lock.withLock { counts.stops } }
    var stopped: Int { lock.withLock { counts.stopped } }

    /// Run `run` (from 1) captures `item`.
    func deliver(_ item: Int, run: Int) { lock.withLock { sinks[run - 1] }(item) }

    private func start(_ sink: @escaping @Sendable (Int) -> Void) async throws {
        lock.withLock { sinks.append(sink) }
        while lock.withLock({ held.start }) { try? await Task.sleep(for: .milliseconds(2)) }
        let refused = lock.withLock { () -> Bool in
            counts.returned += 1
            return refuses
        }
        if refused { throw Refused() }
    }
    func start(microphone: Bool, into sink: @escaping MicrophoneSink) async throws {
        try await start { sink(sound($0)) }
    }
    func start(into sink: @escaping FrameSink) async throws { try await start { sink(picture(), $0) } }
    func stop() {
        lock.withLock { counts.stops += 1 }
        while lock.withLock({ held.stop }) { Thread.sleep(forTimeInterval: 0.002) }
        lock.withLock { counts.stopped += 1 }
    }
    func play(_ samples: [Int16]) {}
}

private final class TakingCore: CoreBridging, @unchecked Sendable {
    let inner: FakeCore, sounds = Taken(), pictures = Taken()
    init(key: UInt = 101) { inner = FakeCore(phoneKey: key) }
    var events: AsyncStream<CoreEvent> { inner.events }
    var inputs: AsyncStream<CoreInput> { inner.inputs }
    var modeSink: @Sendable (LegMode) -> Void { inner.modeSink }
    var phoneKey: UInt { inner.phoneKey }
    var onAudio: CoreAudioHandler?
    var onVideo: CoreVideoHandler?
    func dial(_ target: String, video: Bool) throws(PhoneError) -> UInt64 { try inner.dial(target, video: video) }
    func answer(call: UInt64, video: Bool) throws(PhoneError) {}
    func decline(call: UInt64) throws(PhoneError) {}
    func hangUp(call: UInt64) throws(PhoneError) {}
    func hold(call: UInt64) throws(PhoneError) {}
    func resume(call: UInt64) throws(PhoneError) {}
    func sendDTMF(call: UInt64, digits: String) throws(PhoneError) {}
    func setMuted(_ muted: Bool) throws(PhoneError) {}
    func setCameraEnabled(_ enabled: Bool) throws(PhoneError) {}
    func setInputs(audio: CoreAudioInput, video: CoreVideoInput) {}
    func pushAudio(_ buffer: AVAudioPCMBuffer) throws(PhoneError) { sounds.add(Int(buffer.frameLength)) }
    func pushVideo(_ pixelBuffer: CVPixelBuffer, rotation: Int) throws(PhoneError) { pictures.add(rotation) }
    func stats(call: UInt64) async -> CallStats? { nil }
    func stop() async { await inner.stop() }
}

private final class TakingBridge: BridgeBridging, @unchecked Sendable {
    let sounds = Taken()
    var onAudio: BridgeAudioHandler?
    var onMode: BridgeModeHandler?
    func pushAudio(_ buffer: AVAudioPCMBuffer) throws(PhoneError) { sounds.add(Int(buffer.frameLength)) }
    func focus(_ phone: any CoreBridging, call: UInt64) throws(PhoneError) {}
    func hold(_ phone: any CoreBridging, call: UInt64) throws(PhoneError) {}
    func split(_ phone: any CoreBridging, call: UInt64) throws(PhoneError) {}
    func merge(_ phones: [any CoreBridging], calls: [UInt64]) throws(PhoneError) {}
    func stop() async throws(PhoneError) {}
}

private final class NoSession: SessionDriving {
    func configure(video: Bool) throws {}
    func activate() throws {}
    func deactivate() throws {}
    func overrideSpeaker(_ on: Bool) throws {}
}

/// The sinks that a microphone was given.
private final class Sinks: @unchecked Sendable {
    private let lock = NSLock()
    private var all: [MicrophoneSink] = []
    func add(_ sink: @escaping MicrophoneSink) { lock.withLock { all.append(sink) } }
    var last: MicrophoneSink? { lock.withLock { all.last } }
}

private final class KeepingMic: AudioDriving, @unchecked Sendable {
    private struct Refused: Error {}
    private let sinks: Sinks, succeeds: Bool
    private let lock = NSLock()
    private var held = true
    init(_ sinks: Sinks, succeeds: Bool) { (self.sinks, self.succeeds) = (sinks, succeeds) }
    func release() { lock.withLock { held = false } }
    func start(microphone: Bool, into sink: @escaping MicrophoneSink) async throws {
        sinks.add(sink)
        while lock.withLock({ held }) { try? await Task.sleep(for: .milliseconds(2)) }
        if !succeeds { throw Refused() }
    }
    func stop() {}
    func play(_ samples: [Int16]) {}
}

/// Runs `body` on a thread of its own and waits for it without holding a thread of the tests.
private func onAThread(_ body: @escaping @Sendable () -> Void) async {
    await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
        Thread {
            body()
            done.resume()
        }.start()
    }
}

/// Whether `gate` takes what `run` delivers now.
private func takes(_ gate: DeviceGate, _ run: Int) -> Bool {
    var taken = false
    gate.pass(run) { taken = true }
    return taken
}

/// Runs its block when it goes.
private final class Last: @unchecked Sendable {
    private let body: @Sendable () -> Void
    init(_ body: @escaping @Sendable () -> Void) { self.body = body }
    deinit { body() }
}

private final class Flag: @unchecked Sendable {
    private let lock = NSLock()
    private var value = false
    var on: Bool { get { lock.withLock { value } } set { lock.withLock { value = newValue } } }
}

@MainActor private func until(_ condition: @MainActor () -> Bool) async {
    for _ in 0..<600 where !condition() { try? await Task.sleep(for: .milliseconds(5)) }
}

/// Long enough for what must not happen to have happened.
private func pause() async { try? await Task.sleep(for: .milliseconds(80)) }

/// Each place that takes what a device delivers.
private enum Place: String, CaseIterable, Sendable {
    case phoneMicrophone, phoneCamera, accountsMicrophone, accountsCamera
    var isCamera: Bool { self == .phoneCamera || self == .accountsCamera }
    var isPhone: Bool { self == .phoneMicrophone || self == .phoneCamera }
}

/// A phone or an `Accounts` whose microphone or camera is the device under test; the other device does nothing.
@MainActor private final class Rig {
    let device = Device()
    let taken: Taken
    private let core = TakingCore(), bridge = TakingBridge()
    private(set) var phone: Phone?
    private var accounts: Accounts?

    init(_ place: Place) throws {
        let (device, core) = (device, core)
        let drivers = MediaDrivers(
            audio: { place.isCamera ? SilentAudio() as any AudioDriving : device },
            camera: { place.isCamera ? device as any CameraDriving : SilentCamera() },
            session: SessionOwner(NoSession()), notifications: NotificationCenter())
        taken = place.isCamera ? core.pictures : place.isPhone ? core.sounds : bridge.sounds
        if place.isPhone {
            phone = Phone(core: core, media: .automatic, drivers: drivers)
        } else {
            let made = Accounts(bridge: bridge, media: .automatic, drivers: drivers) { _ throws(PhoneError) in core }
            try made.add(Phone.Account(user: "A", password: "x", domain: "pbx.test"))
            accounts = made
        }
    }

    private var calls: [Call] { phone?.calls ?? accounts?.phones.first?.calls ?? [] }

    func call(_ id: UInt64) async {
        core.inner.send(.call(.created, .fake(id: id, direction: .incoming, state: .active, video: true)))
        await until { calls.contains { $0.id == id } }
    }

    func hangUp(_ id: UInt64) async {
        core.inner.send(.call(.ended, .fake(id: id, direction: .incoming, state: .ended, end: .remoteHangup)))
        await until { !calls.contains { $0.id == id } }
    }

    func release() {
        (phone, accounts) = (nil, nil)
    }

    func switchCamera(_ on: Bool) { (phone ?? accounts?.phones.first)?.isCameraEnabled = on }

    /// Run `run` captures `item` until it has been taken once: the gate opens just after the start has returned.
    func deliverFirst(_ item: Int, run: Int) async {
        await until {
            if device.starts >= run, !taken.all.contains(item) { device.deliver(item, run: run) }
            return taken.all.contains(item)
        }
    }
}

/// What an app or a far end may do while a device starts.
private enum Command: String, CaseIterable, Sendable {
    case muteAndUnmute, cameraOffAndOn, holdAndResume, focus, newCall, remove, stop
    var isForAPhone: Bool { self != .focus && self != .remove }
}

/// A phone with a call, or an `Accounts` whose account A has a call and whose account B gets one where the command needs
/// it; the microphone or the camera is the device under test.
@MainActor private final class PairRig {
    let device = Device(), a = TakingCore(), b = TakingCore(key: 102)
    private let bridge = TakingBridge(), place: Place
    private var phone: Phone?
    private var accounts: Accounts?
    private let accountA = Phone.Account(user: "A", password: "x", domain: "pbx.test")

    init(_ place: Place) throws {
        self.place = place
        let (device, a, b) = (device, a, b)
        let drivers = MediaDrivers(
            audio: { place.isCamera ? SilentAudio() as any AudioDriving : device },
            camera: { place.isCamera ? device as any CameraDriving : SilentCamera() })
        if place.isPhone {
            phone = Phone(core: a, media: .automatic, drivers: drivers)
        } else {
            let made = Accounts(bridge: bridge, media: .automatic, drivers: drivers) { account throws(PhoneError) in
                account.user == "A" ? a : b
            }
            try made.add(accountA)
            try made.add(Phone.Account(user: "B", password: "x", domain: "pbx.test"))
            accounts = made
        }
    }

    /// What each taker of this place was given: the cores of the phones, or the Bridge.
    var taken: [[Int]] {
        switch place {
        case .phoneMicrophone: [a.sounds.all]
        case .phoneCamera: [a.pictures.all]
        case .accountsMicrophone: [bridge.sounds.all]
        case .accountsCamera: [a.pictures.all, b.pictures.all]
        }
    }

    /// The phone that the command is for: the only one, or B's.
    private var target: Phone { phone ?? accounts!.phones.last! }
    private var targetCore: TakingCore { phone == nil ? b : a }

    func call(_ core: TakingCore, _ id: UInt64) async {
        core.inner.send(.call(.created, .fake(id: id, direction: .incoming, state: .active, video: true)))
        let owner = phone ?? accounts!.phones[core === a ? 0 : 1]
        await until { owner.calls.contains { $0.id == id } }
    }

    private func mode(_ mode: LegMode, _ shown: Accounts.Mode) async {
        targetCore.inner.modeSink(mode)
        if accounts != nil { await until { self.target.calls.last?.mode == shown } }
    }

    /// The state in which the item is captured.
    func before(_ command: Command) async throws {
        if accounts != nil, command != .newCall { await call(b, 1) }
        switch command {
        case .muteAndUnmute: target.isMuted = true
        case .cameraOffAndOn: target.isCameraEnabled = false
        case .holdAndResume, .focus:
            if let accounts { try accounts.hold(target.calls.last!) } else { try target.calls.last!.hold() }
            await mode(.held, .held)
        case .newCall, .remove, .stop: break
        }
    }

    /// The command that the item must not outlive; false when nothing runs afterwards.
    func after(_ command: Command) async throws -> Bool {
        switch command {
        case .muteAndUnmute: target.isMuted = false
        case .cameraOffAndOn: target.isCameraEnabled = true
        case .holdAndResume:
            try target.calls.last!.resume()
            await mode(.private, .private)
        case .focus:
            try accounts!.focus(target.calls.last!)
            await mode(.private, .private)
        case .newCall: await call(phone == nil ? b : a, phone == nil ? 1 : 2)
        case .remove: await accounts!.remove(accountA)
        case .stop:
            await phone?.stop()
            _ = await accounts?.stop()
            return false
        }
        return true
    }
}

@MainActor @Suite struct DeviceRunTests {
    /// A call that comes and ends while its start waits for the close of the run before: the device is not started.
    @Test(arguments: Place.allCases)
    fileprivate func aCallThatEndsWhileItsStartWaitsForACloseStartsNothing(place: Place) async throws {
        let rig = try Rig(place), device = rig.device
        await rig.call(1)
        await rig.deliverFirst(1, run: 1)
        await pause()
        device.holdStop(true)
        await rig.hangUp(1)
        await until { device.stops == 1 }
        await rig.call(2)
        await pause()  // its start has got as far as the close
        await rig.hangUp(2)
        device.holdStop(false)
        await until { device.stopped == 1 }
        await pause()
        #expect(device.starts == 1 && device.stops == 1)
    }

    /// What a run captures before its start has returned is never taken; what it captures afterwards is, from the first on.
    @Test(arguments: Place.allCases)
    fileprivate func whatARunCapturesDuringItsStartIsNeverTakenAndWhatFollowsIs(place: Place) async throws {
        let rig = try Rig(place)
        rig.device.holdStart(true)
        await rig.call(1)
        await until { rig.device.starts == 1 }
        rig.device.deliver(1, run: 1)
        rig.device.deliver(2, run: 1)
        rig.device.holdStart(false)
        await until { rig.device.returned == 1 }
        await pause()
        #expect(rig.taken.all == [], "what was captured before the start had succeeded")
        await rig.deliverFirst(3, run: 1)
        rig.device.deliver(4, run: 1)
        #expect(rig.taken.all == [3, 4])
    }

    /// A device that captures on a thread of its own all the time, also while it starts: nothing from before the start
    /// returned is taken, and from the first that is taken on nothing is missing.
    @Test(arguments: Place.allCases)
    fileprivate func aDeviceThatCapturesOnItsOwnThreadIsTakenFromItsStartOnWithoutAGap(place: Place) async throws {
        let rig = try Rig(place), stop = Taken(), sent = Taken()
        rig.device.holdStart(true)
        await rig.call(1)
        await until { rig.device.starts == 1 }
        let device = rig.device
        Thread {
            for item in 1...900 where stop.all.isEmpty {
                device.deliver(item, run: 1)
                sent.add(item)
                usleep(1000)
            }
        }.start()
        await until { sent.all.count > 20 }
        let before = sent.all.count
        #expect(rig.taken.all == [])
        rig.device.holdStart(false)
        await until { rig.taken.all.count > 20 }
        stop.add(1)
        await pause()
        let taken = rig.taken.all, first = taken.first ?? 0
        #expect(first > before, "\(first) was captured before the start returned (\(before))")
        #expect(taken == Array(first..<(first + taken.count)) && taken.last == sent.all.last, "a gap: \(taken)")
    }

    /// Each command that R18 names (and the switch of the camera, a call that begins, a remove and a stop), given while the
    /// device starts: nothing that was captured before it goes to anyone afterwards, and what is captured after the start
    /// has returned goes to whom it should.
    @Test(arguments: Place.allCases, Command.allCases)
    fileprivate func nothingCapturedDuringAStartIsTakenAfterACommand(place: Place, command: Command) async throws {
        guard !place.isPhone || command.isForAPhone else { return }
        let rig = try PairRig(place), device = rig.device
        device.holdStart(true)
        await rig.call(rig.a, 1)
        await until { device.starts == 1 }
        try await rig.before(command)
        device.deliver(1, run: 1)
        let running = try await rig.after(command)
        await pause()
        device.holdStart(false)
        let runs = command == .cameraOffAndOn && place == .phoneCamera ? 2 : 1
        await until { device.returned == runs }
        await pause()
        let nothing = rig.taken.map { _ in [Int]() }
        #expect(rig.taken == nothing, "\(place), \(command): taken after the command: \(rig.taken)")
        if runs == 2 { device.deliver(2, run: 1) }  // (the run that the switch ended)
        if running {
            await until {
                if rig.taken.last == [] { device.deliver(2, run: runs) }
                return rig.taken.last != []
            }
        } else {
            device.deliver(2, run: 1)
        }
        let expected: [[Int]] = !running ? nothing : command == .remove && place.isCamera ? [[], [2]] : rig.taken.map { _ in [2] }
        #expect(rig.taken == expected, "\(place), \(command)")
    }

    /// What an earlier run captured is refused wherever it arrives: while its close hangs (also when the next call is
    /// there), during the next start and after it.
    @Test(arguments: Place.allCases)
    fileprivate func whatAnEarlierRunCapturedIsNeverTakenOnceItsClosingHasBegun(place: Place) async throws {
        let rig = try Rig(place)
        await rig.call(1)
        await rig.deliverFirst(1, run: 1)
        #expect(rig.taken.all == [1])
        rig.device.holdStop(true)
        await rig.hangUp(1)
        await until { rig.device.stops == 1 }
        rig.device.deliver(2, run: 1)
        #expect(rig.taken.all == [1], "while its close hangs")
        rig.device.holdStart(true)
        await rig.call(2)
        await pause()
        rig.device.deliver(3, run: 1)
        #expect(rig.taken.all == [1] && rig.device.starts == 1, "while its close hangs and the next call is there")
        rig.device.holdStop(false)
        await until { rig.device.starts == 2 }
        rig.device.deliver(4, run: 1)
        rig.device.deliver(5, run: 2)
        #expect(rig.taken.all == [1], "during the next start")
        rig.device.holdStart(false)
        await until { rig.device.returned == 2 }
        await pause()
        rig.device.deliver(6, run: 1)
        await rig.deliverFirst(7, run: 2)
        #expect(rig.taken.all == [1, 7], "after the next start")
    }

    /// A call that ends while its device starts: nothing of that run is taken, also when the start still succeeds.
    @Test(arguments: Place.allCases)
    fileprivate func nothingIsTakenFromARunWhoseCallEndedDuringItsStart(place: Place) async throws {
        let rig = try Rig(place)
        rig.device.holdStart(true)
        rig.device.holdStop(true)
        await rig.call(1)
        await until { rig.device.starts == 1 }
        rig.device.deliver(1, run: 1)
        await rig.hangUp(1)
        rig.device.deliver(2, run: 1)
        rig.device.holdStart(false)
        await until { rig.device.stops == 1 }
        rig.device.deliver(3, run: 1)
        rig.device.holdStop(false)
        await until { rig.device.stopped == 1 }
        rig.device.deliver(4, run: 1)
        #expect(rig.taken.all == [])
    }

    /// An interruption while the microphone starts: nothing of that run is taken; the run that follows it is.
    @Test func nothingIsTakenFromARunThatIsInterruptedDuringItsStart() async throws {
        let rig = try Rig(.phoneMicrophone)
        let controller = try #require(rig.phone?.media.audioSession)
        rig.device.holdStart(true)
        await rig.call(1)
        await until { rig.device.starts == 1 }
        rig.device.deliver(1, run: 1)
        controller.interruptionBegan()
        rig.device.deliver(2, run: 1)
        rig.device.holdStart(false)
        await until { rig.device.stopped == 1 }
        rig.device.deliver(3, run: 1)
        #expect(rig.taken.all == [])
        controller.interruptionEnded(shouldResume: true)
        await until { rig.device.returned == 2 }
        await pause()
        rig.device.deliver(4, run: 1)
        await rig.deliverFirst(5, run: 2)
        #expect(rig.taken.all == [5])
    }

    /// The owner goes while its device starts: nothing of that run is taken, and the device is stopped.
    @Test(arguments: Place.allCases)
    fileprivate func nothingIsTakenFromARunWhoseOwnerWentDuringItsStart(place: Place) async throws {
        let rig = try Rig(place)
        rig.device.holdStart(true)
        await rig.call(1)
        await until { rig.device.starts == 1 }
        rig.device.deliver(1, run: 1)
        rig.release()
        await pause()
        rig.device.deliver(2, run: 1)
        rig.device.holdStart(false)
        await until { rig.device.stopped == 1 }
        rig.device.deliver(3, run: 1)
        #expect(rig.taken.all == [] && rig.device.stopped == 1)
    }

    /// Nothing that a refused start captured is taken, then or later.
    @Test(arguments: Place.allCases)
    fileprivate func nothingIsTakenFromARefusedRun(place: Place) async throws {
        let rig = try Rig(place)
        rig.device.holdStart(true)
        rig.device.refuseStarts(true)
        await rig.call(1)
        await until { rig.device.starts == 1 }
        rig.device.deliver(1, run: 1)
        rig.device.holdStart(false)
        await until { rig.device.returned == 1 }
        await pause()
        rig.device.deliver(2, run: 1)
        #expect(rig.taken.all == [])
        rig.device.refuseStarts(false)
        await rig.hangUp(1)
        await rig.call(2)
        await until { rig.device.returned == 2 }
        await pause()
        rig.device.deliver(3, run: 1)
        await rig.deliverFirst(4, run: 2)
        #expect(rig.taken.all == [4] && rig.device.stops == 0)
    }

    /// What a run delivers is never kept, whatever happens to the run (the buffers of a capture are few): not while it
    /// starts, not when its start is refused, and not once it is open or closed.
    @Test(arguments: [true, false])
    func nothingOfWhatARunDeliversIsKept(succeeds: Bool) async throws {
        let sinks = Sinks(), gate = DeviceGate()
        let device = KeepingMic(sinks, succeeds: succeeds)
        let runner = MediaController.audioRunner(
            device, microphone: true, gate: gate, taker: { { _ in } }, opening: {}, failed: {}, started: {}, stopped: {})
        weak var captured: AVAudioPCMBuffer?
        func deliver() throws {
            let buffer = sound(1)
            captured = buffer
            let sink = try #require(sinks.last)
            sink(buffer)
        }
        runner.want(true)
        await until { sinks.last != nil }
        try autoreleasepool { try deliver() }
        #expect(captured == nil, "kept while the start is under way")
        device.release()
        await until { runner.isRunning == succeeds }
        await pause()
        try autoreleasepool { try deliver() }
        #expect(captured == nil && gate.isOpen == succeeds)
        runner.want(false)
        try autoreleasepool { try deliver() }
        #expect(captured == nil && !gate.isOpen)
    }

    /// The gate opens where the start returns: what is captured from then on is taken while the main actor is busy, too.
    @Test func theFirstSoundDoesNotWaitForABusyMainActor() async throws {
        let rig = try Rig(.phoneMicrophone)
        rig.device.holdStart(true)
        await rig.call(1)
        await until { rig.device.starts == 1 }
        rig.device.deliver(1, run: 1)
        rig.device.holdStart(false)
        for _ in 0..<500 where rig.taken.all.isEmpty {  // the main actor does nothing else meanwhile
            usleep(2000)
            rig.device.deliver(2, run: 1)
        }
        #expect(rig.taken.all == [2])
    }

    /// The gate itself: what arrives before it opens is dropped, not taken later; then it takes what arrives.
    @Test func theGateTakesNothingOfAStartAndEverythingAfterIt() {
        let gate = DeviceGate()
        gate.begin()
        #expect(!takes(gate, 1))
        gate.open()
        #expect(takes(gate, 1) && gate.isOpen)
        gate.begin()
        #expect(!takes(gate, 1) && !takes(gate, 2), "the next run starts")
        gate.open()
        #expect(!takes(gate, 1) && takes(gate, 2))
    }

    /// A closing that begins during a start leaves the gate closed when the start returns.
    @Test func aClosingThatBeginsWhileTheGateOpensLeavesItClosed() {
        let gate = DeviceGate()
        gate.begin()
        gate.close()
        gate.open()
        #expect(!gate.isOpen && !takes(gate, 1))
    }

    /// Once its owner has gone nothing opens the gate again: not the start that is under way, not one that waited its turn.
    @Test func aGateWhoseOwnerHasGoneNeverOpensAgain() {
        for wasOpen in [false, true] {
            let gate = DeviceGate()
            gate.begin()
            if wasOpen { gate.open() }
            gate.ownerGone()
            #expect(!takes(gate, 1))
            gate.open()
            #expect(!takes(gate, 1))
            gate.close()
            gate.begin()
            gate.open()
            #expect(!gate.isOpen && !takes(gate, 2))
        }
    }

    /// The check and the push are one step: once a closing has returned no push of that run is under way, and while a run
    /// is open no push of an earlier one is. (Four threads deliver for every run, while a fifth begins and ends runs. They
    /// fight for the gate's lock, so none of them is the main thread: other tests that measure time run beside this one.)
    @Test func noPushOutlivesTheClosingOfItsRun() async {
        let gate = DeviceGate(), stop = Flag(), closed = Flag(), begun = Flag(), late = Taken(), pushes = Taken(), finished = Taken()
        closed.on = true
        for _ in 0..<4 {
            Thread {
                while !stop.on {
                    let run = gate.run
                    gate.pass(run) {
                        sched_yield()
                        if closed.on || begun.on != (run % 2 == 1) { late.add(run) }
                        pushes.add(run)
                    }
                    sched_yield()  // a turn for the thread that ends the run
                }
                finished.add(1)
            }.start()
        }
        await onAThread {
            for round in 0..<400 {
                gate.begin()
                begun.on = gate.run % 2 == 1  // (which run is the newest one)
                closed.on = false
                gate.open()
                if round % 4 == 0 { usleep(1000) } else { sched_yield() }
                gate.close()
                closed.on = true
            }
            stop.on = true
            while finished.all.count < 4 { usleep(1000) }
        }
        #expect(finished.all.count == 4 && pushes.all.count > 100, "\(pushes.all.count) pushes")
        #expect(late.all.isEmpty, "\(late.all.count) of \(pushes.all.count) pushes outlived their run")
    }

    /// What a sink holds for its push is let go only after the gate's lock: it may be the last reference, and what goes
    /// with it may close the gate.
    @Test(arguments: ["microphone", "camera"])
    func theLastReferenceOfWhatAPushHoldsMayCloseTheGate(what: String) async {
        let gate = DeviceGate(), device = Device(), done = Flag()
        let last: @Sendable () -> Last = { Last { gate.ownerGone() } }
        let start: MediaController.Runner
        if what == "microphone" {
            start = MediaController.audioRunner(
                device, microphone: true, gate: gate,
                taker: {
                    let held = last()
                    return { _ in withExtendedLifetime(held) {} }
                }, opening: {}, failed: {}, started: {}, stopped: {})
        } else {
            start = MediaController.Runner(
                gate: gate,
                start: MediaController.cameraStart(device, gate: gate) {
                    let held = last()
                    return { _, _ in withExtendedLifetime(held) {} }
                }, stop: { device.stop() }, started: {}, stopped: {})
        }
        start.want(true)
        await until { gate.isOpen }
        Thread {
            device.deliver(1, run: 1)
            done.on = true
        }.start()
        await until { done.on }
        #expect(done.on, "the thread waits for itself")
        if done.on {
            #expect(!takes(gate, 1))
        } else {
            _ = Unmanaged.passRetained(start)  // (its deinit would wait for that thread, too)
        }
    }

    /// The real camera's `stop()` returns only when the work before it on its queue, and its own, is done. (The queue is
    /// held here; no camera is opened.)
    @Test func theCamerasStopWaitsUntilTheCaptureHasStopped() async throws {
        try #require(DeviceHooks.guardIsOn)
        let camera = CameraCapture(), hold = DispatchSemaphore(value: 0), returned = Taken()
        camera.queue.async { hold.wait() }
        DispatchQueue.global().async {
            camera.stop()
            returned.add(1)
        }
        await pause()
        #expect(returned.all == [], "stop() returned before its work was done")
        hold.signal()
        await until { returned.all == [1] }
        #expect(returned.all == [1])
    }
}

/// What needs a main actor that waits or is busy for a moment: one test at a time, and briefly, because other tests that
/// measure time run beside these.
@MainActor @Suite(.serialized) struct BusyMainActorRunTests {
    /// A callback of one run that stands still in the middle of its push never feeds a later run: that begins only when
    /// the push is over, so what it captures comes after it.
    @Test(arguments: Place.allCases, ["next call", "camera off and on"])
    fileprivate func aStalledPushOfOneRunIsOverBeforeTheNextRunBegins(place: Place, change: String) async throws {
        guard place.isCamera || change == "next call" else { return }
        let rig = try Rig(place), device = rig.device, taken = rig.taken
        await rig.call(1)
        await rig.deliverFirst(9, run: 1)
        taken.stall(at: 1)
        Thread { device.deliver(1, run: 1) }.start()
        await until { taken.isStalled }
        taken.goOn(when: 2, orAfter: 120)
        if change == "next call" {
            await rig.hangUp(1)
            await rig.call(2)
        } else {
            rig.switchCamera(false)
            rig.switchCamera(true)
        }
        await rig.deliverFirst(2, run: 2)
        await until { taken.all.count == 3 }
        #expect(taken.all == [9, 1, 2], "\(place), \(change)")
    }

    /// A call that ends, or is interrupted, during a start that returns while the main actor is busy: nothing is taken,
    /// although the runner has not yet learned that the start has returned.
    @Test(arguments: Place.allCases, ["end", "interruption"])
    fileprivate func nothingIsTakenFromAnUnwantedStartThatReturnsWhileTheMainActorIsBusy(
        place: Place, what: String
    ) async throws {
        guard what == "end" || place == .phoneMicrophone else { return }
        let rig = try Rig(place), device = rig.device
        device.holdStart(true)
        await rig.call(1)
        await until { device.starts == 1 }
        if what == "end" {
            await rig.hangUp(1)
        } else {
            try #require(rig.phone?.media.audioSession).interruptionBegan()
        }
        device.holdStart(false)
        for item in 1...30 {  // the main actor does nothing else meanwhile
            usleep(1000)
            device.deliver(item, run: 1)
        }
        #expect(device.returned == 1 && rig.taken.all == [], "\(rig.taken.all.count) were taken")
    }
}
