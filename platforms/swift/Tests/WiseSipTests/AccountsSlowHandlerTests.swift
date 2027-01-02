import AVFoundation
import Foundation
import Testing

@testable import WiseSip

private final class Flag: @unchecked Sendable {
    private let lock = NSLock()
    private var value = false
    var on: Bool { get { lock.withLock { value } } set { lock.withLock { value = newValue } } }
}

@MainActor private func until(_ condition: @MainActor () -> Bool, tries: Int = 1000) async {
    for _ in 0..<tries where !condition() { try? await Task.sleep(for: .milliseconds(10)) }
}

/// The Core's callbacks wait for each other (an end waits for a running mode, a phone's stop for its callbacks), so
/// nothing of the SDK may wait for a callback or hand work to a thread that waits for one. Here the app's speaker handler
/// (it runs on the Bridge's events thread, the one that tells the modes) is blocked while the call is ended in each
/// way, the phone is stopped, removed, or the whole `Accounts` stopped: everything finishes, in the order of R13 and R7,
/// also when several mode changes are queued behind the blocked thread (the Core keeps only the newest of them).
@MainActor @Suite(.serialized) struct AccountsSlowHandlerTests {
    @Test(
        .enabled(if: TestServer.current != nil),
        arguments: ["hang up", "remote hang up", "phone stop", "remove", "accounts stop"])
    func aBlockedSpeakerHandlerDoesNotBlockTheEndOfACallAStopOrARemove(how: String) async throws {
        try #require(DeviceHooks.guardIsOn)
        let server = try #require(TestServer.current)
        let bridge = try BridgeCore(playbackRate: 8000, toneHz: 1000)
        let accounts = Accounts(bridge: bridge, media: .custom) { account throws(PhoneError) in
            try CoreBridge(
                config: CoreConfig(
                    user: account.user, password: account.password, domain: account.domain, port: account.port,
                    bridge: bridge.handle))
        }
        let me = Phone.Account(user: "2301", password: server.users[0].password, domain: server.host, port: server.port)
        let other = Phone.Account(user: "2302", password: server.users[0].password, domain: server.host, port: server.port)
        let phone = try accounts.add(me)
        let far = try Phone(account: other, media: .custom)
        await until { [phone, far].allSatisfy { if case .registered = $0.registration { true } else { false } } }

        // A slow consumer of the events, as an app's would be.
        var events: [String] = []
        let reading = Task { @MainActor in
            for await event in accounts.events {
                switch event.kind {
                case .mode(let call, let mode): events.append("mode \(mode) \(call.id)")
                case .call(let call): events.append("call \(call.id)")
                case .incoming(let call): events.append("incoming \(call.id)")
                case .registration, .message: break
                }
                try? await Task.sleep(for: .milliseconds(50))
            }
        }

        let call = try accounts.startCall(from: me, to: other.user, video: false)
        await until { far.incomingCall != nil }
        try far.incomingCall?.answer(video: false)
        await until { call.mode == .private }
        try #require(call.mode == .private)

        let block = Flag(), entered = Flag(), release = Flag()
        accounts.onAudio = { _ in
            guard block.on else { return }
            entered.on = true
            for _ in 0..<4000 where !release.on { usleep(5000) }
        }
        block.on = true
        await until { entered.on }
        try #require(entered.on, "the Bridge gave no speaker audio")

        // Mode changes queue up behind the blocked thread; the Core keeps the newest of them.
        for _ in 0..<2 {
            try accounts.hold(call)
            try accounts.focus(call)
        }

        var stopResult: PhoneError??
        let stopping: Task<Void, Never>?
        switch how {
        case "hang up": try call.hangUp(); stopping = nil
        case "remote hang up": try far.activeCall?.hangUp(); stopping = nil
        case "phone stop": stopping = Task { @MainActor in await phone.stop() }
        case "remove": stopping = Task { @MainActor in await accounts.remove(me) }
        default: stopping = Task { @MainActor in stopResult = .some(await accounts.stop()) }
        }
        // The call ends and its end is told while the speaker handler is still blocked (the Bridge's stop alone has to wait for it).
        await until { if case .ended = call.state { true } else { false } }
        let endedWhileBlocked = { if case .ended = call.state { true } else { false } }()
        #expect(endedWhileBlocked, "\(how): the call's end waited for the blocked handler")
        if how == "phone stop" || how == "remove" { await stopping?.value }

        release.on = true
        await stopping?.value
        if how == "accounts stop" { #expect(stopResult == .some(nil), "the stop answered \(String(describing: stopResult))") }
        try await Task.sleep(for: .milliseconds(500))
        if how != "accounts stop" {
            far.onAudio = nil
            _ = await accounts.stop()
        }
        await far.stop()
        // The reader is slow: the end has been read when a call event comes after the idle.
        await until {
            guard let idle = events.lastIndex(of: "mode idle \(call.id)") else { return false }
            return events[idle...].contains("call \(call.id)")
        }
        try await Task.sleep(for: .milliseconds(300))  // anything that wrongly follows the end would be read by now
        reading.cancel()

        // R13 and R7: the call's last event is a call event (its end); a mode that was not idle gets its idle just before
        // it; no mode event follows. (A Call is a reference: its state when an event is read is not told by the event.)
        let mine = events.filter { $0.hasSuffix(" \(call.id)") }
        #expect(mine.last == "call \(call.id)", "\(how): events of the call: \(mine)")
        let nonIdle = mine.contains { $0.hasPrefix("mode") && !$0.hasPrefix("mode idle") }
        if nonIdle { #expect(mine.dropLast().last == "mode idle \(call.id)", "\(how): events of the call: \(mine)") }
        #expect(mine.filter { $0 == "mode idle \(call.id)" }.count == 1, "\(how): events of the call: \(mine)")
        #expect(call.mode == .idle, "\(how): the call's mode is \(call.mode)")
        #expect({ if case .ended = call.state { true } else { false } }(), "\(how): the call did not end")
    }
}
