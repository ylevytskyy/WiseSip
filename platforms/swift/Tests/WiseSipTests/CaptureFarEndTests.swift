import AVFoundation
import Foundation
import Testing

@testable import WiseSip

/// R18 on the real Core: sound that the microphone captured while its start was held open, before a command, is not heard
/// by a far end after it; sound from after the start's return is. (The microphone is a fake: nothing is opened.)

private final class HeldMic: AudioDriving, @unchecked Sendable {
    private let lock = NSLock()
    private var held = true, returned = false, kept: MicrophoneSink?
    var sink: MicrophoneSink? { lock.withLock { kept } }
    var hasStarted: Bool { lock.withLock { returned } }
    func release() { lock.withLock { held = false } }
    func start(microphone: Bool, into sink: @escaping MicrophoneSink) async throws {
        lock.withLock { kept = sink }
        while lock.withLock({ held }) { try? await Task.sleep(for: .milliseconds(2)) }
        lock.withLock { returned = true }
    }
    func stop() {}
    func play(_ samples: [Int16]) {}
}

/// The loudest sample that a far end heard since it was last asked.
private final class Peak: @unchecked Sendable {
    private let lock = NSLock()
    private var value = 0
    func add(_ buffer: AVAudioPCMBuffer) {
        guard let samples = buffer.int16ChannelData?[0] else { return }
        let peak = (0..<Int(buffer.frameLength)).map { abs(Int(samples[$0])) }.max() ?? 0
        lock.withLock { value = max(value, peak) }
    }
    func take() -> Int { lock.withLock { defer { value = 0 }; return value } }
}

@MainActor private func until(_ condition: @MainActor () -> Bool) async {
    for _ in 0..<1000 where !condition() { try? await Task.sleep(for: .milliseconds(5)) }
}

@MainActor private func isRegistered(_ phone: Phone) -> Bool {
    if case .registered = phone.registration { true } else { false }
}

/// 200 ms of a loud tone, 20 ms at a time.
private func speak(into sink: MicrophoneSink) async throws {
    let format = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 48000, channels: 1, interleaved: true)!
    for _ in 0..<10 {
        let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 960)!
        buffer.frameLength = 960
        for i in 0..<960 { buffer.int16ChannelData![0][i] = Int16(8000 * sin(2 * .pi * 440 * Double(i) / 48000)) }
        sink(buffer)
        try await Task.sleep(for: .milliseconds(20))
    }
}

@MainActor @Suite(.serialized) struct CaptureFarEndTests {
    private func account(_ user: String, _ server: TestServer) -> Phone.Account {
        Phone.Account(user: user, password: server.users[0].password, domain: server.host, port: server.port)
    }

    @Test(.enabled(if: TestServer.current != nil), arguments: ["unmute", "resume"])
    func whatAPhoneCapturedBeforeACommandDuringTheStartIsNotHeardAfterIt(command: String) async throws {
        try #require(DeviceHooks.guardIsOn)
        let server = try #require(TestServer.current), mic = HeldMic(), peak = Peak()
        let user = command == "unmute" ? "2511" : "2513", peer = command == "unmute" ? "2512" : "2514"
        let near = Phone(
            core: try CoreBridge(config: CoreConfig(user: user, password: server.users[0].password, domain: server.host, port: server.port)),
            media: .automatic, drivers: MediaDrivers(audio: { mic }, camera: { SilentCamera() }))
        let far = try Phone(account: account(peer, server), media: .custom)
        far.onAudio = { peak.add($0) }
        await until { isRegistered(near) && isRegistered(far) }
        let call = try near.startCall(to: peer, video: false)
        await until { far.incomingCall != nil }
        try far.incomingCall?.answer(video: false)
        await until { call.state == .active && mic.sink != nil }
        let sink = try #require(mic.sink)
        if command == "unmute" {
            near.isMuted = true
        } else {
            try call.hold()
            await until { call.isOnHold }
            try #require(call.isOnHold)
        }
        try await speak(into: sink)
        if command == "unmute" {
            near.isMuted = false
        } else {
            try await Task.sleep(for: .milliseconds(400))  // a re-INVITE straight after the ACK is refused
            try call.resume()
            await until { !call.isOnHold }
            try #require(!call.isOnHold)
        }
        try await Task.sleep(for: .milliseconds(300))
        mic.release()
        await until { mic.hasStarted }
        try await Task.sleep(for: .milliseconds(700))
        #expect(peak.take() < 500, "\(command): the far end heard what was captured before it")
        try await speak(into: sink)
        try await speak(into: sink)
        try await Task.sleep(for: .milliseconds(300))
        #expect(peak.take() > 1000, "\(command): what was captured after the start is not heard")
        await far.stop()
        await near.stop()
    }

    /// The same for the microphone of all accounts: the far end of a call that begins, or gets the focus back, during the
    /// start hears nothing from before that.
    @Test(.enabled(if: TestServer.current != nil), arguments: ["new call", "focus"])
    func whatAllAccountsCapturedBeforeACommandDuringTheStartIsNotHeardAfterIt(command: String) async throws {
        try #require(DeviceHooks.guardIsOn)
        let server = try #require(TestServer.current), mic = HeldMic(), bridge = try BridgeCore(playbackRate: 48000)
        let accounts = Accounts(
            bridge: bridge, media: .automatic, drivers: MediaDrivers(audio: { mic }, camera: { SilentCamera() })
        ) { account throws(PhoneError) in
            try CoreBridge(
                config: CoreConfig(
                    user: account.user, password: account.password, domain: account.domain, port: account.port,
                    bridge: bridge.handle))
        }
        let tag = command == "focus" ? "253" : "252"
        let a = account(tag + "1", server), b = account(tag + "2", server)
        let phones = [try accounts.add(a), try accounts.add(b)]
        let far1 = try Phone(account: account(tag + "3", server), media: .custom)
        let far2 = try Phone(account: account(tag + "4", server), media: .custom)
        let peak1 = Peak(), peak2 = Peak()
        far1.onAudio = { peak1.add($0) }
        far2.onAudio = { peak2.add($0) }
        await until { (phones + [far1, far2]).allSatisfy(isRegistered) }
        let one = try accounts.startCall(from: a, to: tag + "3", video: false)
        await until { far1.incomingCall != nil }
        try far1.incomingCall?.answer(video: false)
        await until { one.mode == .private && mic.sink != nil }
        let sink = try #require(mic.sink)
        if command == "new call" { try await speak(into: sink) }
        let two = try accounts.startCall(from: b, to: tag + "4", video: false)
        await until { far2.incomingCall != nil }
        try far2.incomingCall?.answer(video: false)
        await until { two.mode == .private && one.mode == .held }
        if command == "focus" {
            try await speak(into: sink)
            try await Task.sleep(for: .milliseconds(400))  // as above
            try accounts.focus(one)
            await until { one.mode == .private && two.mode == .held }
        }
        let (hears, peak) = command == "focus" ? (one, peak1) : (two, peak2)
        try #require(hears.mode == .private)
        try await Task.sleep(for: .milliseconds(400))
        mic.release()
        await until { mic.hasStarted }
        try await Task.sleep(for: .milliseconds(700))
        #expect(peak1.take() < 500 && peak2.take() < 500, "\(command): a far end heard what was captured before it")
        try await speak(into: sink)
        try await speak(into: sink)
        try await Task.sleep(for: .milliseconds(300))
        #expect(peak.take() > 1000, "\(command): what was captured after the start is not heard")
        await far1.stop()
        await far2.stop()
        _ = await accounts.stop()
    }
}
