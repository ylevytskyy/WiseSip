import AVFoundation
import Foundation
import Testing

@testable import WiseSip

private final class Flag: @unchecked Sendable {
    private let lock = NSLock()
    private var value = false
    var on: Bool { get { lock.withLock { value } } set { lock.withLock { value = newValue } } }
}

private final class WeakAccounts: @unchecked Sendable { weak var value: Accounts? }

@MainActor private func until(_ condition: @MainActor () -> Bool, tries: Int = 1000) async {
    for _ in 0..<tries where !condition() { try? await Task.sleep(for: .milliseconds(10)) }
}

/// What the Core still runs after an `Accounts` is dropped without `stop`, by the pointers of its Bridge and phone.
@MainActor @Suite(.serialized) struct AccountsNativeDropTests {
    private func made(_ server: TestServer, toneHz: UInt32 = 0) throws -> (Accounts, Phone, UInt, UInt) {
        let bridge = try BridgeCore(playbackRate: 8000, toneHz: toneHz)
        let accounts = Accounts(bridge: bridge, media: .custom) { account throws(PhoneError) in
            try CoreBridge(
                config: CoreConfig(
                    user: account.user, password: account.password, domain: account.domain, port: account.port,
                    bridge: bridge.handle))
        }
        let me = Phone.Account(
            user: "8" + server.users[0].name, password: server.users[0].password, domain: server.host, port: server.port)
        let phone = try accounts.add(me)
        // An address that an earlier test's object had is free to be given again: forget what was recorded for it.
        BackgroundStop.forget(UInt(bitPattern: bridge.handle))
        BackgroundStop.forget(phone.legCore.phoneKey)
        return (accounts, phone, UInt(bitPattern: bridge.handle), phone.legCore.phoneKey)
    }

    private func finished(_ keys: UInt...) -> Bool { keys.allSatisfy { BackgroundStop.hasFinished($0) } }

    @Test(.enabled(if: TestServer.current != nil), arguments: ["nothing", "events", "phone", "call"])
    func aDroppedAccountsStopsItsPhoneAndItsBridgeAndEndsItsEvents(keep: String) async throws {
        try #require(DeviceHooks.guardIsOn)
        let server = try #require(TestServer.current)
        var kept: [Any] = []
        let ended = Flag()
        var bridgeKey: UInt = 0, phoneKey: UInt = 0
        var reader: Task<Void, Never>?
        func scope() async throws {
            let (accounts, phone, bridgePointer, phonePointer) = try made(server)
            (bridgeKey, phoneKey) = (bridgePointer, phonePointer)
            await until { if case .registered = phone.registration { true } else { false } }
            let call = try accounts.startCall(from: phone.account!, to: "nobody", video: false)
            // The app holds the events stream (not read yet) and reads it only after the drop: it ends, with what came before.
            let events = accounts.events
            kept.append(events)
            if keep != "events" { kept.removeLast(); reader = Task { for await _ in events {}; ended.on = true } }
            if keep == "phone" { kept.append(phone) }
            if keep == "call" { kept.append(call) }
        }
        try await scope()
        let dropped = ContinuousClock.now
        if keep == "events" {
            let stream = try #require(kept.first as? AsyncStream<Accounts.Event>)
            reader = Task { for await _ in stream {}; ended.on = true }
        }
        await until({ ended.on }, tries: 300)
        #expect(ended.on, "keep \(keep): the events stream did not end when the Accounts was dropped")
        if keep == "phone" || keep == "call" {
            // The app still holds the phone (or its call): it runs, and so does the Bridge that is stopped after it.
            try await Task.sleep(for: .seconds(1))
            #expect(!finished(phoneKey), "keep \(keep): the phone was stopped under the app")
            kept.removeAll()
        }
        await until { finished(phoneKey, bridgeKey) }
        print("NATIVE DROP keep \(keep): both stopped \(dropped.duration(to: .now)) after the drop")
        #expect(finished(phoneKey), "keep \(keep): the native phone is still running")
        #expect(finished(bridgeKey), "keep \(keep): the native Bridge is still running")
        reader?.cancel()
    }

    /// The last reference to the `Accounts` is released inside the app's `onAudio`, on the Bridge's own thread.
    @Test(.enabled(if: TestServer.current != nil))
    func theLastReferenceReleasedInsideOnAudioStopsTheNativePhoneAndBridge() async throws {
        try #require(DeviceHooks.guardIsOn)
        let server = try #require(TestServer.current)
        let box = WeakAccounts(), entered = Flag(), go = Flag()
        var bridgeKey: UInt = 0, phoneKey: UInt = 0
        func scope() async throws {
            let (accounts, phone, bridgePointer, phonePointer) = try made(server, toneHz: 1000)
            (bridgeKey, phoneKey) = (bridgePointer, phonePointer)
            await until { if case .registered = phone.registration { true } else { false } }
            box.value = accounts
            accounts.onAudio = { _ in
                guard !entered.on, let strong = box.value else { return }
                withExtendedLifetime(strong) {
                    entered.on = true
                    for _ in 0..<600 where !go.on { usleep(5000) }
                }
            }
            await until { entered.on }
            try #require(entered.on, "the Bridge gave no audio")
        }
        try await scope()
        try await Task.sleep(for: .milliseconds(300))
        go.on = true
        await until { finished(phoneKey, bridgeKey) }
        #expect(box.value == nil)
        #expect(finished(phoneKey), "the native phone is still running")
        #expect(finished(bridgeKey), "the native Bridge is still running")
    }
}
