import AVFoundation
import Foundation
import Testing

@testable import WiseSip

/// Drivers that keep the sink of their run, as the real `AudioIO` and `CameraCapture` do, count their starts and
/// stops and open nothing.
private final class KeepAudio: AudioDriving, @unchecked Sendable {
    private let lock = NSLock()
    private var counts = (starts: 0, stops: 0)
    private var kept: MicrophoneSink?
    var starts: Int { lock.withLock { counts.starts } }
    var stops: Int { lock.withLock { counts.stops } }
    func start(microphone: Bool, into sink: @escaping MicrophoneSink) async throws {
        lock.withLock {
            kept = sink
            counts.starts += 1
        }
    }
    func stop() { lock.withLock { counts.stops += 1 } }
    func play(_ samples: [Int16]) {}
}

private final class KeepCamera: CameraDriving, @unchecked Sendable {
    private let lock = NSLock()
    private var counts = (starts: 0, stops: 0)
    private var kept: FrameSink?
    var starts: Int { lock.withLock { counts.starts } }
    var stops: Int { lock.withLock { counts.stops } }
    func start(into sink: @escaping FrameSink) async throws {
        lock.withLock {
            kept = sink
            counts.starts += 1
        }
    }
    func stop() { lock.withLock { counts.stops += 1 } }
    var session: AVCaptureSession? { nil }
}

private final class Made: @unchecked Sendable {
    private let lock = NSLock()
    private var audio: [KeepAudio] = []
    private var cameras: [KeepCamera] = []
    func add(_ device: KeepAudio) { lock.withLock { audio.append(device) } }
    func add(_ device: KeepCamera) { lock.withLock { cameras.append(device) } }
    var audios: [KeepAudio] { lock.withLock { audio } }
    var cams: [KeepCamera] { lock.withLock { cameras } }
}

/// Devices whose start does not return until `release`.
private final class HeldAudio: AudioDriving, @unchecked Sendable {
    private let lock = NSLock()
    private var counts = (starts: 0, stops: 0, released: false)
    var starts: Int { lock.withLock { counts.starts } }
    var stops: Int { lock.withLock { counts.stops } }
    func release() { lock.withLock { counts.released = true } }
    func start(microphone: Bool, into sink: @escaping MicrophoneSink) async throws {
        lock.withLock { counts.starts += 1 }
        while !lock.withLock({ counts.released }) { try await Task.sleep(for: .milliseconds(5)) }
    }
    func stop() { lock.withLock { counts.stops += 1 } }
    func play(_ samples: [Int16]) {}
}

private final class HeldCamera: CameraDriving, @unchecked Sendable {
    private let lock = NSLock()
    private var counts = (starts: 0, stops: 0, released: false)
    var starts: Int { lock.withLock { counts.starts } }
    var stops: Int { lock.withLock { counts.stops } }
    func release() { lock.withLock { counts.released = true } }
    func start(into sink: @escaping FrameSink) async throws {
        lock.withLock { counts.starts += 1 }
        while !lock.withLock({ counts.released }) { try await Task.sleep(for: .milliseconds(5)) }
    }
    func stop() { lock.withLock { counts.stops += 1 } }
    var session: AVCaptureSession? { nil }
}

@MainActor private func until(_ condition: @MainActor () -> Bool, tries: Int = 500) async {
    for _ in 0..<tries where !condition() { try? await Task.sleep(for: .milliseconds(10)) }
}

@MainActor @Suite(.serialized) struct AccountsDropTests {
    /// An `Accounts` dropped without `stop` frees its phone and stops the devices it started, in every media mode,
    /// with and without a call up (real Core, drivers that keep their callbacks and open nothing).
    @Test(.enabled(if: TestServer.current != nil), arguments: [MediaOptions.custom, .synthetic, .automatic], [false, true])
    func droppedWithoutStopFreesThePhoneAndStopsTheDevices(media: MediaOptions, callUp: Bool) async throws {
        try #require(DeviceHooks.guardIsOn)
        let server = try #require(TestServer.current)
        let made = Made()
        weak var core: CoreBridge?
        weak var weakBridge: BridgeCore?
        var far: Phone?
        func scope() async throws {
            let bridge = try BridgeCore(playbackRate: 8000)
            weakBridge = bridge
            let drivers = MediaDrivers(
                audio: {
                    let device = KeepAudio()
                    made.add(device)
                    return device
                },
                camera: {
                    let device = KeepCamera()
                    made.add(device)
                    return device
                })
            let accounts = Accounts(bridge: bridge, media: media, drivers: drivers) { account throws(PhoneError) in
                let phone = try CoreBridge(
                    config: CoreConfig(
                        user: account.user, password: account.password, domain: account.domain, port: account.port,
                        bridge: bridge.handle))
                core = phone
                return phone
            }
            let me = Phone.Account(
                user: "6" + server.users[0].name, password: server.users[0].password, domain: server.host, port: server.port)
            let phone = try accounts.add(me)
            if callUp {
                let other = Phone.Account(
                    user: "6" + server.users[1].name, password: server.users[1].password, domain: server.host,
                    port: server.port)
                let peer = try Phone(account: other, media: .custom)
                far = peer
                await until { if case .registered = phone.registration, case .registered = peer.registration { true } else { false } }
                let call = try accounts.startCall(from: me, to: other.user, video: true)
                await until { peer.incomingCall != nil }
                try peer.incomingCall?.answer(video: true)
                await until { call.state == .active }
                try #require(call.state == .active, "the call did not come up")
                await until { media == .custom || !made.audios.isEmpty && made.audios.allSatisfy { $0.starts > 0 } }
            }
        }
        try await scope()
        await until { core == nil && weakBridge == nil }
        let alive = core != nil
        let bridgeAlive = weakBridge != nil
        await far?.stop()
        await core?.stop()
        #expect(!bridgeAlive, "\(media), call up \(callUp): the Bridge is alive after the Accounts was dropped")
        #expect(!alive, "\(media), call up \(callUp): the Core's phone is alive after the Accounts was dropped")
        for device in made.audios { #expect(device.stops >= device.starts, "audio device: \(device.starts) starts, \(device.stops) stops") }
        for device in made.cams { #expect(device.stops >= device.starts, "camera: \(device.starts) starts, \(device.stops) stops") }
        if callUp && media == .automatic { #expect(made.audios.contains { $0.starts > 0 }, "the call never started the device") }
    }

    /// A device that is still starting when the `Accounts` goes (dropped, or `stop`ped) is stopped when its start returns.
    @Test(arguments: ["dropped", "stopped"])
    func aDeviceStillStartingWhenTheAccountsGoesIsStoppedWhenItsStartReturns(how: String) async throws {
        try #require(DeviceHooks.guardIsOn)
        let audio = HeldAudio(), camera = HeldCamera()
        let core = FakeCore(phoneKey: 101)
        func scope() async throws {
            var accounts: Accounts? = Accounts(
                bridge: FakeBridge(), media: .automatic,
                drivers: MediaDrivers(audio: { audio }, camera: { camera })
            ) { _ throws(PhoneError) in core }
            try accounts?.add(Phone.Account(user: "A", password: "x", domain: "pbx.test"))
            core.send(.call(.created, .fake(id: 1, direction: .incoming, state: .active, video: true)))
            await until { audio.starts == 1 && camera.starts == 1 }
            try #require(audio.starts == 1 && camera.starts == 1, "the devices did not start")
            if how == "stopped" { _ = await accounts?.stop() }
            accounts = nil
        }
        try await scope()
        try await Task.sleep(for: .milliseconds(200))
        #expect(audio.stops == 0 && camera.stops == 0, "stopped before its start returned")
        audio.release()
        camera.release()
        await until { audio.stops >= 1 && camera.stops >= 1 }
        #expect(audio.stops == 1, "\(how): the audio device was stopped \(audio.stops) times after its late start")
        #expect(camera.stops == 1, "\(how): the camera was stopped \(camera.stops) times after its late start")
    }

    /// A start that is queued behind another (the device was wanted, not wanted, wanted again) does not open the device
    /// when its owner has gone by the time its turn comes: it is never started, so there is nothing to stop.
    @Test func aQueuedStartDoesNotOpenTheDeviceAfterItsOwnerHasGone() async throws {
        try #require(DeviceHooks.guardIsOn)
        let audio = HeldAudio()
        let core = FakeCore(phoneKey: 101)
        func scope() async throws {
            let accounts = Accounts(
                bridge: FakeBridge(), media: .automatic,
                drivers: MediaDrivers(audio: { audio }, camera: { SilentCamera() })
            ) { _ throws(PhoneError) in core }
            try accounts.add(Phone.Account(user: "A", password: "x", domain: "pbx.test"))
            core.send(.call(.created, .fake(id: 1, direction: .incoming, state: .active, video: false)))
            await until { audio.starts == 1 }
            try #require(audio.starts == 1, "the first start did not begin")
            // The call ends and another comes up: the second start waits for the first, which is held open.
            core.send(.call(.ended, .fake(id: 1, direction: .incoming, state: .ended, end: .remoteHangup)))
            core.send(.call(.created, .fake(id: 2, direction: .incoming, state: .active, video: false)))
            await until { accounts.phones.first?.calls.first?.id == 2 }
            try await Task.sleep(for: .milliseconds(100))
        }
        try await scope()  // the Accounts is dropped here, with the second start still queued
        audio.release()
        try await Task.sleep(for: .milliseconds(500))
        #expect(audio.starts == 1, "the queued start opened the device after its owner had gone (\(audio.starts) starts)")
        #expect(audio.stops == 1, "\(audio.stops) stops")
    }

    /// A plain `Phone` (no `Accounts`) whose owner goes while its devices are starting, or while a start waits its turn,
    /// is not left with a device on: each start that is made is stopped, and a start that is not yet made is never made.
    @Test(arguments: ["during", "before"])
    func aPhoneDroppedWhileItsDevicesStartLeavesNoDeviceOn(when: String) async throws {
        try #require(DeviceHooks.guardIsOn)
        let audio = HeldAudio(), camera = HeldCamera()
        let core = FakeCore(phoneKey: 101)
        func scope() async throws {
            let phone = Phone(
                core: core, media: .automatic, drivers: MediaDrivers(audio: { audio }, camera: { camera }))
            core.send(.call(.created, .fake(id: 1, direction: .incoming, state: .active, video: true)))
            await until { audio.starts == 1 && camera.starts == 1 }
            try #require(audio.starts == 1 && camera.starts == 1, "the devices did not start")
            if when == "before" {
                // The call ends and another comes up: the second starts wait behind the first, which is held open.
                core.send(.call(.ended, .fake(id: 1, direction: .incoming, state: .ended, end: .remoteHangup)))
                core.send(.call(.created, .fake(id: 2, direction: .incoming, state: .active, video: true)))
                await until { phone.calls.first?.id == 2 }
                try await Task.sleep(for: .milliseconds(100))
            }
            _ = phone
        }
        try await scope()  // the phone is dropped here
        try await Task.sleep(for: .milliseconds(200))
        audio.release()
        camera.release()
        try await Task.sleep(for: .milliseconds(500))
        #expect(audio.stops == audio.starts && audio.starts == 1, "\(when): audio \(audio.starts) starts, \(audio.stops) stops")
        #expect(camera.stops == camera.starts && camera.starts == 1, "\(when): camera \(camera.starts) starts, \(camera.stops) stops")
    }

    /// The runner itself: its owner goes while the start is under way; the late start is stopped.
    @Test func aRunnerWhoseOwnerWentDuringItsStartStopsTheDevice() async throws {
        let audio = HeldAudio()
        func scope() async {
            let runner = MediaController.Runner(
                start: {
                    do { try await audio.start(microphone: true, into: { _ in }); return true } catch { return false }
                },
                stop: { audio.stop() }, started: {}, stopped: {})
            runner.want(true)
            await until { audio.starts == 1 }
        }
        await scope()
        try await Task.sleep(for: .milliseconds(100))
        audio.release()
        await until { audio.stops == 1 }
        #expect(audio.starts == 1 && audio.stops == 1, "\(audio.starts) starts, \(audio.stops) stops")
    }

    /// A camera whose position is being set when the owner goes is not started afterwards: the start looks at its owner
    /// and its epoch again after the position, so nothing is opened just to be closed.
    @Test func aCameraStartDoesNotRunWhenTheOwnerWentWhileItsPositionWasBeingSet() async throws {
        try #require(DeviceHooks.guardIsOn)
        final class Positioned: CameraDriving, @unchecked Sendable {
            private let lock = NSLock()
            private var counts = (starts: 0, stops: 0, positions: 0, released: false)
            var starts: Int { lock.withLock { counts.starts } }
            var stops: Int { lock.withLock { counts.stops } }
            var positions: Int { lock.withLock { counts.positions } }
            func release() { lock.withLock { counts.released = true } }
            func start(into sink: @escaping FrameSink) async throws { lock.withLock { counts.starts += 1 } }
            func stop() { lock.withLock { counts.stops += 1 } }
            var session: AVCaptureSession? { nil }
            func setPosition(_ position: CameraPosition) async throws {
                lock.withLock { counts.positions += 1 }
                while !lock.withLock({ counts.released }) { try await Task.sleep(for: .milliseconds(5)) }
            }
        }
        let camera = Positioned()
        let core = FakeCore(phoneKey: 101)
        func scope() async throws {
            let phone = Phone(
                core: core, media: .automatic, drivers: MediaDrivers(audio: { SilentAudio() }, camera: { camera }))
            phone.cameraPosition = .back  // not the position the camera starts with: the start sets it first
            core.send(.call(.created, .fake(id: 1, direction: .incoming, state: .active, video: true)))
            await until { camera.positions == 1 }
            try #require(camera.positions == 1, "the camera did not begin to set its position")
            _ = phone
        }
        try await scope()  // the phone, so its media controller and runners, is gone while the position is being set
        try await Task.sleep(for: .milliseconds(100))
        camera.release()
        try await Task.sleep(for: .milliseconds(400))
        #expect(camera.starts == 0, "the camera was opened after its owner had gone (\(camera.starts) starts, \(camera.stops) stops)")
    }

    // MARK: R17: the devices follow at once

    /// A phone whose stop is held open: it records that it was asked to stop, and finishes when released.
    private final class HeldStopCore: CoreBridging, @unchecked Sendable {
        let inner: FakeCore
        private let lock = NSLock()
        private var asked = false
        private var released = false
        init(phoneKey: UInt) { inner = FakeCore(phoneKey: phoneKey) }
        var wasAskedToStop: Bool { lock.withLock { asked } }
        func release() { lock.withLock { released = true } }
        var events: AsyncStream<CoreEvent> { inner.events }
        var inputs: AsyncStream<CoreInput> { inner.inputs }
        var modeSink: @Sendable (LegMode) -> Void { inner.modeSink }
        var phoneKey: UInt { inner.phoneKey }
        var onAudio: CoreAudioHandler? {
            get { inner.onAudio }
            set { inner.onAudio = newValue }
        }
        var onVideo: CoreVideoHandler? {
            get { inner.onVideo }
            set { inner.onVideo = newValue }
        }
        func dial(_ target: String, video: Bool) throws(PhoneError) -> UInt64 { try inner.dial(target, video: video) }
        func answer(call: UInt64, video: Bool) throws(PhoneError) { try inner.answer(call: call, video: video) }
        func decline(call: UInt64) throws(PhoneError) { try inner.decline(call: call) }
        func hangUp(call: UInt64) throws(PhoneError) { try inner.hangUp(call: call) }
        func hold(call: UInt64) throws(PhoneError) { try inner.hold(call: call) }
        func resume(call: UInt64) throws(PhoneError) { try inner.resume(call: call) }
        func sendDTMF(call: UInt64, digits: String) throws(PhoneError) { try inner.sendDTMF(call: call, digits: digits) }
        func setMuted(_ muted: Bool) throws(PhoneError) {}
        func setCameraEnabled(_ enabled: Bool) throws(PhoneError) {}
        func setInputs(audio: CoreAudioInput, video: CoreVideoInput) {}
        func stats(call: UInt64) async -> CallStats? { nil }
        func stop() async {
            lock.withLock { asked = true }
            while !lock.withLock({ released }) { try? await Task.sleep(for: .milliseconds(5)) }
            await inner.stop()
        }
    }

    /// `Accounts.stop` closes the devices first, asks every phone to stop at once (the one a removal is already stopping
    /// included), then waits for all of them, then stops the Bridge.
    @Test func stopClosesTheDevicesFirstAsksEveryPhoneAtOnceAndWaitsForAHeldRemoval() async throws {
        try #require(DeviceHooks.guardIsOn)
        let audio = KeepAudio(), camera = KeepCamera()
        let coreA = HeldStopCore(phoneKey: 101), coreB = HeldStopCore(phoneKey: 102), coreC = HeldStopCore(phoneKey: 103)
        let cores: [any CoreBridging] = [coreA, coreB, coreC]
        final class Queue: @unchecked Sendable { var list: [any CoreBridging]; init(_ list: [any CoreBridging]) { self.list = list } }
        let queue = Queue(cores)
        let bridge = FakeBridge()
        let accounts = Accounts(
            bridge: bridge, media: .automatic,
            drivers: MediaDrivers(audio: { audio }, camera: { camera })
        ) { _ throws(PhoneError) in queue.list.removeFirst() }
        let a = Phone.Account(user: "A", password: "x", domain: "pbx.test")
        let b = Phone.Account(user: "B", password: "x", domain: "pbx.test")
        let c = Phone.Account(user: "C", password: "x", domain: "pbx.test")
        for account in [a, b, c] { _ = try accounts.add(account) }
        coreA.inner.send(.call(.created, .fake(id: 1, direction: .incoming, state: .active, video: true)))
        coreB.inner.send(.call(.created, .fake(id: 1, direction: .incoming, state: .active, video: true)))
        await until { audio.starts == 1 && camera.starts == 1 }
        try #require(audio.starts == 1 && camera.starts == 1, "the devices did not start")

        let removing = Task { @MainActor in await accounts.remove(a) }  // A's stop is held open
        await until { coreA.wasAskedToStop }
        #expect(audio.stops == 0 && camera.stops == 0, "calls on B are still up: the devices stay for them")
        bridge.watch([coreA.inner, coreB.inner, coreC.inner])
        let stopping = Task { @MainActor in await accounts.stop() }
        await until { audio.stops == 1 && camera.stops == 1 }
        #expect(audio.stops == 1 && camera.stops == 1, "the devices were not closed when the stop began")
        await until { coreB.wasAskedToStop && coreC.wasAskedToStop }
        #expect(coreB.wasAskedToStop && coreC.wasAskedToStop, "the other phones were not asked to stop at once")
        try await Task.sleep(for: .milliseconds(100))
        #expect(bridge.stopCount == 0, "the Bridge was stopped while phones were still stopping")

        coreB.release()
        coreC.release()
        try await Task.sleep(for: .milliseconds(100))
        #expect(bridge.stopCount == 0, "the Bridge was stopped before the removal's phone had stopped")
        coreA.release()
        #expect(await stopping.value == nil)
        await removing.value
        #expect(bridge.stopCount == 1)
        #expect(bridge.phonesStoppedFirst == true)
        #expect(audio.stops == 1 && camera.stops == 1, "a device was stopped twice, or started again")
        #expect(audio.starts == 1 && camera.starts == 1)
    }

    /// A remove that takes the last active call out closes the devices as it begins, not when its phone has stopped.
    @Test func removeClosesTheDevicesAsItBeginsWhenNoOtherCallNeedsThem() async throws {
        try #require(DeviceHooks.guardIsOn)
        let audio = KeepAudio(), camera = KeepCamera()
        let coreA = HeldStopCore(phoneKey: 101), coreB = HeldStopCore(phoneKey: 102)
        final class Queue: @unchecked Sendable { var list: [any CoreBridging]; init(_ list: [any CoreBridging]) { self.list = list } }
        let queue = Queue([coreA, coreB])
        let accounts = Accounts(
            bridge: FakeBridge(), media: .automatic,
            drivers: MediaDrivers(audio: { audio }, camera: { camera })
        ) { _ throws(PhoneError) in queue.list.removeFirst() }
        let a = Phone.Account(user: "A", password: "x", domain: "pbx.test")
        let b = Phone.Account(user: "B", password: "x", domain: "pbx.test")
        _ = try accounts.add(a)
        _ = try accounts.add(b)
        coreA.inner.send(.call(.created, .fake(id: 1, direction: .incoming, state: .active, video: true)))
        await until { audio.starts == 1 && camera.starts == 1 }
        let removing = Task { @MainActor in await accounts.remove(a) }
        await until { audio.stops == 1 && camera.stops == 1 }
        #expect(audio.stops == 1 && camera.stops == 1, "the devices stayed open while the removed phone was stopping")
        #expect(!coreA.inner.commands.contains(.stop), "the removed phone had not been held open")
        coreA.release()
        await removing.value
        coreB.release()
        _ = await accounts.stop()
    }

    /// A call that becomes active while `stop()` is under way opens no device: they stay closed once the stop has begun.
    @Test func aCallThatBecomesActiveDuringTheStopOpensNoDevice() async throws {
        try #require(DeviceHooks.guardIsOn)
        let audio = KeepAudio(), camera = KeepCamera()
        let coreA = HeldStopCore(phoneKey: 101), coreB = HeldStopCore(phoneKey: 102)
        final class Queue: @unchecked Sendable { var list: [any CoreBridging]; init(_ list: [any CoreBridging]) { self.list = list } }
        let queue = Queue([coreA, coreB])
        let accounts = Accounts(
            bridge: FakeBridge(), media: .automatic,
            drivers: MediaDrivers(audio: { audio }, camera: { camera })
        ) { _ throws(PhoneError) in queue.list.removeFirst() }
        _ = try accounts.add(Phone.Account(user: "A", password: "x", domain: "pbx.test"))
        let phoneB = try accounts.add(Phone.Account(user: "B", password: "x", domain: "pbx.test"))
        coreA.inner.send(.call(.created, .fake(id: 1, direction: .incoming, state: .active, video: true)))
        await until { audio.starts == 1 && camera.starts == 1 }
        let stopping = Task { @MainActor in await accounts.stop() }
        await until { coreA.wasAskedToStop && coreB.wasAskedToStop && audio.stops == 1 }
        // B's call comes up while both phones are still stopping.
        coreB.inner.send(.call(.created, .fake(id: 5, direction: .incoming, state: .active, video: true)))
        await until { phoneB.newestActiveCall?.state == .active }
        try #require(phoneB.newestActiveCall?.state == .active, "the call did not come up")
        try await Task.sleep(for: .milliseconds(200))
        #expect(audio.starts == 1 && camera.starts == 1, "a device was opened after the stop had begun: \(audio.starts), \(camera.starts)")
        coreA.release()
        coreB.release()
        #expect(await stopping.value == nil)
        #expect(audio.starts == 1 && camera.starts == 1)
        #expect(audio.stops == audio.starts && camera.stops == camera.starts)
    }
}
