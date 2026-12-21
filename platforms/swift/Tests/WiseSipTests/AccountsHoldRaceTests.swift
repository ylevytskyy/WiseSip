import AVFoundation
import Foundation
import Testing

@testable import WiseSip

private final class Peak: @unchecked Sendable {
    private let lock = NSLock()
    private var peak = 0
    func add(_ buffer: AVAudioPCMBuffer) {
        guard let samples = buffer.int16ChannelData else { return }
        var most = 0
        for index in 0..<Int(buffer.frameLength) { most = max(most, abs(Int(samples[0][index]))) }
        lock.withLock { peak = max(peak, most) }
    }
    func take() -> Int { lock.withLock { defer { peak = 0 }; return peak } }
}

@MainActor private func until(_ condition: @MainActor () -> Bool, tries: Int = 500) async {
    for _ in 0..<tries where !condition() { try? await Task.sleep(for: .milliseconds(10)) }
}

@MainActor @Suite(.serialized) struct AccountsHoldRaceTests {
    /// A held call is given the focus (or resumed) and held again at once, before the app has read the new mode: the
    /// hold is sent, accepted, and the far end hears nothing from the microphone afterwards. Real Core. 3 rounds (about
    /// 4 s) by default, enough to catch the hold that is not sent; `WISESIP_TEST_HOLD_ROUNDS=100` runs 100. What 3 rounds
    /// cannot catch: a rare interleaving, and what takes time, such as a call that the far end gives up after a lost ACK
    /// of the resume (about 32 s); only the long run has a chance to see those.
    @Test(.enabled(if: TestServer.current != nil), arguments: ["focus", "resume"])
    func holdRightAfterFocusOrResumeSilencesTheFarEnd(how: String) async throws {
        try #require(DeviceHooks.guardIsOn)
        let server = try #require(TestServer.current)
        let bridge = try BridgeCore(playbackRate: 8000, toneHz: 1000)
        let accounts = Accounts(bridge: bridge, media: .custom) { account throws(PhoneError) in
            try CoreBridge(
                config: CoreConfig(
                    user: account.user, password: account.password, domain: account.domain, port: account.port,
                    bridge: bridge.handle))
        }
        let me = Phone.Account(
            user: "1" + server.users[0].name, password: server.users[0].password, domain: server.host, port: server.port)
        let other = Phone.Account(
            user: "1" + server.users[1].name, password: server.users[1].password, domain: server.host, port: server.port)
        let phone = try accounts.add(me)
        let far = try Phone(account: other, media: .custom)
        let peak = Peak()
        far.onAudio = { peak.add($0) }
        await until { if case .registered = phone.registration, case .registered = far.registration { true } else { false } }
        let call = try accounts.startCall(from: me, to: other.user, video: false)
        await until { far.incomingCall != nil }
        try far.incomingCall?.answer(video: false)
        await until { call.mode == .private }
        try #require(call.mode == .private)

        var loud: [String] = []
        var answers: [String: Int] = [:]
        let rounds = Int(ProcessInfo.processInfo.environment["WISESIP_TEST_HOLD_ROUNDS"] ?? "") ?? 3
        for round in 0..<rounds {
            if case .ended(let end) = call.state { loud.append("round \(round): the call ended: \(end)"); break }
            do throws(PhoneError) { try accounts.hold(call) } catch {
                loud.append("round \(round): the first hold of the round answered \(error); state \(call.state) mode \(call.mode)")
                break
            }
            await until { call.mode == .held }
            try await Task.sleep(for: .milliseconds(100))
            var up = "ok"
            do throws(PhoneError) {
                if how == "focus" { try accounts.focus(call) } else { try call.resume() }
            } catch { up = "\(error)" }
            var again = "ok"
            do throws(PhoneError) { try accounts.hold(call) } catch { again = "\(error)" }
            answers[again, default: 0] += 1
            try await Task.sleep(for: .milliseconds(250))
            _ = peak.take()
            try await Task.sleep(for: .milliseconds(300))
            let heard = peak.take()
            if heard > 0 { loud.append("round \(round): \(how) \(up), hold \(again), mode \(call.mode), far peak \(heard)") }
            if call.mode != .held { loud.append("round \(round): mode \(call.mode) after the hold") }
        }
        print("HOLD RACE \(how): second hold answers \(answers)")
        #expect(loud.isEmpty, "the far end heard the microphone after a hold: \(loud.prefix(5))")
        await far.stop()
        _ = await accounts.stop()
    }

    /// What the Core answers to `hold`, on the real Core: a hold of a call held by us is `wrongState` (success for the app
    /// once the app sees the call active), a call the far end holds is held by us as any other, and a call that has ended
    /// there is `noSuchCall` and never success.
    @Test(.enabled(if: TestServer.current != nil))
    func holdOnTheRealCoreIsSuccessOnlyForACallHeldByUsAndNeverForOneThatEnded() async throws {
        try #require(DeviceHooks.guardIsOn)
        let server = try #require(TestServer.current)
        func session() async throws -> (Accounts, Phone, Call) {
            let bridge = try BridgeCore(playbackRate: 8000, toneHz: 1000)
            let accounts = Accounts(bridge: bridge, media: .custom) { account throws(PhoneError) in
                try CoreBridge(
                    config: CoreConfig(
                        user: account.user, password: account.password, domain: account.domain, port: account.port,
                        bridge: bridge.handle))
            }
            let me = Phone.Account(
                user: "1" + server.users[0].name, password: server.users[0].password, domain: server.host, port: server.port)
            let other = Phone.Account(
                user: "1" + server.users[1].name, password: server.users[1].password, domain: server.host, port: server.port)
            let phone = try accounts.add(me)
            let far = try Phone(account: other, media: .custom)
            await until { if case .registered = phone.registration, case .registered = far.registration { true } else { false } }
            let call = try accounts.startCall(from: me, to: other.user, video: false)
            await until { far.incomingCall != nil }
            try far.incomingCall?.answer(video: false)
            await until { call.mode == .private && far.activeCall?.state == .active }
            return (accounts, far, call)
        }

        // Held by us twice: both are success; the Core's own answer to the second is wrongState.
        do {
            let (accounts, far, call) = try await session()
            try accounts.hold(call)
            try accounts.hold(call)
            await until { call.mode == .held }
            try accounts.hold(call)
            #expect(call.mode == .held)
            await far.stop()
            _ = await accounts.stop()
        }
        // Held by the far end only: our hold is a hold, not "already held".
        do {
            let (accounts, far, call) = try await session()
            try far.activeCall?.hold()
            await until { call.isRemoteOnHold }
            try accounts.hold(call)
            await until { call.mode == .held }
            #expect(call.mode == .held, "the hold of a call the far end holds was taken for done")
            await far.stop()
            _ = await accounts.stop()
        }
        // A call that ends: from the first answer of noSuchCall on, nothing reports success.
        do {
            let (accounts, far, call) = try await session()
            try far.activeCall?.hangUp()
            var answers: [String] = []
            for _ in 0..<200 {
                do throws(PhoneError) { try accounts.hold(call); answers.append("ok") } catch { answers.append("\(error)") }
                try await Task.sleep(for: .milliseconds(5))
                if answers.contains("noSuchCall") && { if case .ended = call.state { true } else { false } }() { break }
            }
            let firstRefusal = try #require(answers.firstIndex { $0 != "ok" }, "every hold of an ending call succeeded")
            #expect(answers[firstRefusal...].allSatisfy { $0 == "noSuchCall" || $0 == "invalidArgument" || $0 == "noSuchCall" }, "\(answers)")
            #expect(answers[firstRefusal] == "noSuchCall", "\(answers)")
            await far.stop()
            _ = await accounts.stop()
        }
    }
}
