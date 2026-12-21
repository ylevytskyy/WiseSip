import AVFoundation
import CoreVideo
import Foundation
import Testing

@testable import WiseSip

private final class Feed: CameraDriving, @unchecked Sendable {
    private let lock = NSLock()
    private var current: (@Sendable (CVPixelBuffer, Int) -> Void)?
    var sink: (@Sendable (CVPixelBuffer, Int) -> Void)? {
        get { lock.withLock { current } }
        set { lock.withLock { current = newValue } }
    }
    func start(into sink: @escaping FrameSink) async throws { self.sink = sink }
    func stop() {}
    var session: AVCaptureSession? { nil }
}

private final class Counting: AudioDriving, @unchecked Sendable {
    private let lock = NSLock()
    private var counts = (starts: 0, stops: 0)
    var starts: Int { lock.withLock { counts.starts } }
    var stops: Int { lock.withLock { counts.stops } }
    func start(microphone: Bool, into sink: @escaping MicrophoneSink) async throws { lock.withLock { counts.starts += 1 } }
    func stop() { lock.withLock { counts.stops += 1 } }
    func play(_ samples: [Int16]) {}
}

private final class CountingCamera: CameraDriving, @unchecked Sendable {
    private let lock = NSLock()
    private var counts = (starts: 0, stops: 0)
    private var current: (@Sendable (CVPixelBuffer, Int) -> Void)?
    var sink: (@Sendable (CVPixelBuffer, Int) -> Void)? {
        get { lock.withLock { current } }
        set { lock.withLock { current = newValue } }
    }
    var starts: Int { lock.withLock { counts.starts } }
    var stops: Int { lock.withLock { counts.stops } }
    func start(into sink: @escaping FrameSink) async throws {
        self.sink = sink
        lock.withLock { counts.starts += 1 }
    }
    func stop() { lock.withLock { counts.stops += 1 } }
    var session: AVCaptureSession? { nil }
}

private final class Lumas: @unchecked Sendable {
    private let lock = NSLock()
    private var values: [Int] = []
    func add(_ value: Int) { lock.withLock { values.append(value) } }
    var all: [Int] { lock.withLock { values } }
}

/// A solid picture: BGRA, white or black.
private func solid(_ level: UInt8) -> CVPixelBuffer {
    var buffer: CVPixelBuffer?
    CVPixelBufferCreate(nil, 320, 240, kCVPixelFormatType_32BGRA, nil, &buffer)
    let picture = buffer!
    CVPixelBufferLockBaseAddress(picture, [])
    let base = CVPixelBufferGetBaseAddress(picture)!.assumingMemoryBound(to: UInt8.self)
    for index in 0..<(CVPixelBufferGetBytesPerRow(picture) * 240) { base[index] = index % 4 == 3 ? 255 : level }
    CVPixelBufferUnlockBaseAddress(picture, [])
    return picture
}

/// The mean of the luma plane (NV12) of a received picture.
private func luma(_ frame: VideoFrame) -> Int? {
    guard let buffer = frame.makePixelBuffer(), CVPixelBufferGetPlaneCount(buffer) >= 1 else { return nil }
    CVPixelBufferLockBaseAddress(buffer, .readOnly)
    defer { CVPixelBufferUnlockBaseAddress(buffer, .readOnly) }
    guard let base = CVPixelBufferGetBaseAddressOfPlane(buffer, 0) else { return nil }
    let width = CVPixelBufferGetWidthOfPlane(buffer, 0), height = CVPixelBufferGetHeightOfPlane(buffer, 0)
    let rowBytes = CVPixelBufferGetBytesPerRowOfPlane(buffer, 0)
    var sum = 0, count = 0
    for row in stride(from: 0, to: height, by: 8) {
        let line = base.advanced(by: row * rowBytes).assumingMemoryBound(to: UInt8.self)
        for column in stride(from: 0, to: width, by: 8) { sum += Int(line[column]); count += 1 }
    }
    return count == 0 ? nil : sum / count
}

@MainActor private func until(_ condition: @MainActor () -> Bool, tries: Int = 1000) async {
    for _ in 0..<tries where !condition() { try? await Task.sleep(for: .milliseconds(10)) }
}

@MainActor @Suite(.serialized) struct AccountsFarEndTests {
    /// A far end that gets an idle phone's next video call never sees an old picture: the camera's pictures that came
    /// while the phone was idle (white) went to no phone with a call, so none waits in its slot; the far end sees only
    /// what the camera gives after the call has begun (black). Real Core.
    @Test(.enabled(if: TestServer.current != nil)) func theFarEndOfAnIdlePhonesNextVideoCallNeverSeesAnOldPicture() async throws {
        try #require(DeviceHooks.guardIsOn)
        let server = try #require(TestServer.current)
        let camera = Feed()
        let bridge = try BridgeCore(playbackRate: 8000)
        let accounts = Accounts(
            bridge: bridge, media: .automatic,
            drivers: MediaDrivers(audio: { SilentAudio() }, camera: { camera })
        ) { account throws(PhoneError) in
            try CoreBridge(
                config: CoreConfig(
                    user: account.user, password: account.password, domain: account.domain, port: account.port,
                    bridge: bridge.handle))
        }
        func account(_ tag: String) -> Phone.Account {
            Phone.Account(user: "2" + tag, password: server.users[0].password, domain: server.host, port: server.port)
        }
        let idle = account("411"), busy = account("412")
        let phoneIdle = try accounts.add(idle), phoneBusy = try accounts.add(busy)
        let farIdle = try Phone(account: account("413"), media: .custom)
        let farBusy = try Phone(account: account("414"), media: .custom)
        await until {
            [phoneIdle, phoneBusy, farIdle, farBusy].allSatisfy { if case .registered = $0.registration { true } else { false } }
        }
        // The busy phone has a video call, so the shared camera runs, and the idle phone has none.
        let busyCall = try accounts.startCall(from: busy, to: "2414", video: true)
        await until { farBusy.incomingCall != nil }
        try farBusy.incomingCall?.answer(video: true)
        await until { busyCall.state == .active && camera.sink != nil }
        let sink = try #require(camera.sink, "the camera did not start")
        for _ in 0..<8 {
            sink(solid(255), 0)
            try await Task.sleep(for: .milliseconds(66))
        }

        // The idle phone now makes its video call; the far end answers and reads the pictures it gets.
        let call = try accounts.startCall(from: idle, to: "2413", video: true)
        await until { farIdle.incomingCall != nil }
        let incoming = try #require(farIdle.incomingCall)
        let seen = Lumas()
        let reading = Task { @MainActor in
            for await frame in incoming.videoFrames { if let value = luma(frame) { seen.add(value) } }
        }
        try incoming.answer(video: true)
        await until { call.state == .active }
        for _ in 0..<30 {
            sink(solid(0), 0)
            try await Task.sleep(for: .milliseconds(66))
        }
        try await Task.sleep(for: .milliseconds(300))
        reading.cancel()
        let lumas = seen.all
        #expect(lumas.count >= 3, "the far end got \(lumas.count) pictures")
        #expect(lumas.allSatisfy { $0 < 120 }, "the far end saw an old picture: lumas \(lumas)")
        await farIdle.stop()
        await farBusy.stop()
        _ = await accounts.stop()
    }

    /// A held call that is resumed gets the pictures again, on the real Core: the far end sees pictures after `focus`.
    @Test(.enabled(if: TestServer.current != nil)) func aHeldCallThatIsResumedGetsThePicturesAgain() async throws {
        try #require(DeviceHooks.guardIsOn)
        let server = try #require(TestServer.current)
        let camera = Feed()
        let bridge = try BridgeCore(playbackRate: 8000)
        let accounts = Accounts(
            bridge: bridge, media: .automatic,
            drivers: MediaDrivers(audio: { SilentAudio() }, camera: { camera })
        ) { account throws(PhoneError) in
            try CoreBridge(
                config: CoreConfig(
                    user: account.user, password: account.password, domain: account.domain, port: account.port,
                    bridge: bridge.handle))
        }
        let me = Phone.Account(user: "2431", password: server.users[0].password, domain: server.host, port: server.port)
        let phone = try accounts.add(me)
        let far = try Phone(
            account: Phone.Account(user: "2432", password: server.users[0].password, domain: server.host, port: server.port),
            media: .custom)
        await until { [phone, far].allSatisfy { if case .registered = $0.registration { true } else { false } } }
        let call = try accounts.startCall(from: me, to: "2432", video: true)
        await until { far.incomingCall != nil }
        let incoming = try #require(far.incomingCall)
        let seen = Lumas()
        let reading = Task { @MainActor in for await frame in incoming.videoFrames { if let value = luma(frame) { seen.add(value) } } }
        try incoming.answer(video: true)
        await until { call.mode == .private && camera.sink != nil }
        let sink = try #require(camera.sink)
        for _ in 0..<6 { sink(solid(0), 0); try await Task.sleep(for: .milliseconds(66)) }
        try accounts.hold(call)
        await until { call.mode == .held }
        try await Task.sleep(for: .milliseconds(400))
        let beforeResume = seen.all.count
        try accounts.focus(call)  // the resume
        await until { call.mode == .private }
        for _ in 0..<20 { sink(solid(0), 0); try await Task.sleep(for: .milliseconds(66)) }
        try await Task.sleep(for: .milliseconds(300))
        reading.cancel()
        #expect(seen.all.count > beforeResume + 2, "no pictures after the resume: \(beforeResume) before, \(seen.all.count) after")
        await far.stop()
        _ = await accounts.stop()
    }

    #if os(macOS)
    /// The Core's silent server: the proxy of this test is stopped (SIGSTOP) once two calls are up on two accounts.
    private func startProxy() throws -> (Process, UInt16) {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let binary = root.appendingPathComponent("target/release/wisesip-testproxy")
        let process = Process()
        process.executableURL = binary
        process.arguments = ["--port", "0"]
        let out = Pipe()
        process.standardOutput = out
        process.standardError = out
        try process.run()
        var text = ""
        let deadline = Date().addingTimeInterval(10)
        while Date() < deadline {
            let data = out.fileHandleForReading.availableData
            text += String(decoding: data, as: UTF8.self)
            if let range = text.range(of: "LISTENING ") {
                let digits = text[range.upperBound...].prefix { $0.isNumber }
                if let port = UInt16(digits) { return (process, port) }
            }
            if data.isEmpty { Thread.sleep(forTimeInterval: 0.05) }
        }
        process.terminate()
        throw PhoneError.unsupported
    }

    /// With a server that no longer answers, `Accounts.stop` closes the devices at once and stops the phones together:
    /// two calls up, each phone's stop takes about 5 s, the whole stop about 5 s and not about 10 s. Real Core.
    @Test(.enabled(if: FileManager.default.fileExists(atPath: #filePath.replacingOccurrences(of: "platforms/swift/Tests/WiseSipTests/AccountsFarEndTests.swift", with: "target/release/wisesip-testproxy"))))
    func withASilentServerStopClosesTheDevicesAtOnceAndStopsThePhonesTogether() async throws {
        try #require(DeviceHooks.guardIsOn)
        let (proxy, port) = try startProxy()
        defer { kill(proxy.processIdentifier, SIGKILL) }
        let audio = Counting(), cameraDevice = CountingCamera()
        let bridge = try BridgeCore(playbackRate: 8000)
        let accounts = Accounts(
            bridge: bridge, media: .automatic,
            drivers: MediaDrivers(audio: { audio }, camera: { cameraDevice })
        ) { account throws(PhoneError) in
            try CoreBridge(
                config: CoreConfig(
                    user: account.user, password: account.password, domain: account.domain, port: account.port,
                    bridge: bridge.handle))
        }
        func account(_ tag: String) -> Phone.Account { Phone.Account(user: "2" + tag, password: "x", domain: "127.0.0.1", port: port) }
        let one = account("421"), two = account("422")
        let phoneOne = try accounts.add(one), phoneTwo = try accounts.add(two)
        let farOne = try Phone(account: account("423"), media: .custom)
        let farTwo = try Phone(account: account("424"), media: .custom)
        await until {
            [phoneOne, phoneTwo, farOne, farTwo].allSatisfy { if case .registered = $0.registration { true } else { false } }
        }
        let callOne = try accounts.startCall(from: one, to: "2423", video: true)
        let callTwo = try accounts.startCall(from: two, to: "2424", video: true)
        await until { farOne.incomingCall != nil && farTwo.incomingCall != nil }
        try farOne.incomingCall?.answer(video: true)
        try farTwo.incomingCall?.answer(video: true)
        await until { callOne.state == .active && callTwo.state == .active && audio.starts == 1 && cameraDevice.starts == 1 }
        try #require(callOne.state == .active && callTwo.state == .active, "the calls did not come up")

        kill(proxy.processIdentifier, SIGSTOP)  // from now on nobody answers
        let began = ContinuousClock.now
        let stopping = Task { @MainActor in await accounts.stop() }
        await until({ audio.stops == 1 && cameraDevice.stops == 1 }, tries: 100)
        let closedAfter = began.duration(to: .now)
        #expect(audio.stops == 1 && cameraDevice.stops == 1, "the devices were not closed at once")
        #expect(closedAfter < .seconds(1), "the devices closed after \(closedAfter)")
        let result = await stopping.value
        let took = began.duration(to: .now)
        print("SILENT SERVER stop: devices closed after \(closedAfter), whole stop \(took), result \(String(describing: result))")
        #expect(result == nil)
        #expect(took < .seconds(8.5), "the stop took \(took): the phones were stopped one after another")
    }
    #endif
}
