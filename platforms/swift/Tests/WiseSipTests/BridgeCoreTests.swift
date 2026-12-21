import AVFoundation
import CWiseSip
import Foundation
import Testing

@testable import WiseSip

private let server = TestServer.current
private let serverNote: Comment = "run through scripts/with-testproxy.sh to set WISESIP_TEST_SERVER"

/// The phones of these tests. Suites run in parallel and `CoreBridgeTests` registers `a` and `b` at
/// the same time, so on the testproxy (which takes any name) these get names of their own; a second
/// registration of `b` would take `CoreBridgeTests`' incoming call.
private func bridgeUsers(_ server: TestServer) -> (TestServer.User, TestServer.User) {
    guard server.kind == "testproxy" else { return (server.a, server.b) }
    return (
        TestServer.User(name: "7" + server.a.name, password: server.a.password),
        TestServer.User(name: "7" + server.b.name, password: server.b.password)
    )
}

@Suite(.serialized) struct BridgeCoreTests {
    @Test("the new status numbers become merged and notMerged")
    func newStatuses() {
        #expect(PhoneError(status: Int32(WS_ERR_MERGED)) == .merged)
        #expect(PhoneError(status: 9) == .merged)
        #expect(PhoneError(status: 10) == .notMerged)
        #expect(PhoneError(status: 11) == .unsupported)
    }

    @Test(.enabled(if: server != nil, serverNote))
    func aBridgeStartsAHostedPhoneRegistersAndStopNeedsThePhoneStoppedFirst() async throws {
        let server = try #require(server)
        let (userA, _) = bridgeUsers(server)
        let bridge = try BridgeCore(playbackRate: 8000, toneHz: 1000)
        let phone = try CoreBridge(
            config: CoreConfig(
                user: userA.name, password: userA.password, domain: server.host, port: server.port,
                toneHz: 0, bridge: bridge.handle))
        #expect(phone.phoneKey != 0)

        var registered = false
        for await event in phone.events {
            if event.kind == .registration, event.registration.state == .registered {
                registered = true
                break
            }
        }
        #expect(registered, "the bridged phone never registered")

        await #expect(throws: PhoneError.wrongState) { try await bridge.stop() }
        await phone.stop()
        #expect(phone.phoneKey == 0)
        try await bridge.stop()
    }

    @Test(.enabled(if: server != nil, serverNote))
    func routingWithoutACallIsRefusedAndAStrangerPhoneIsInvalid() async throws {
        let server = try #require(server)
        let (userA, userB) = bridgeUsers(server)
        let bridge = try BridgeCore(playbackRate: 8000)
        let phone = try CoreBridge(
            config: CoreConfig(
                user: userA.name, password: userA.password, domain: server.host, port: server.port,
                bridge: bridge.handle))
        let stranger = try CoreBridge(
            config: CoreConfig(user: userB.name, password: userB.password, domain: server.host, port: server.port))

        #expect(throws: PhoneError.noSuchCall) { try bridge.focus(phone, call: 1) }
        #expect(throws: PhoneError.noSuchCall) { try bridge.hold(phone, call: 1) }
        #expect(throws: PhoneError.noSuchCall) { try bridge.split(phone, call: 1) }
        #expect(throws: PhoneError.noSuchCall) { try bridge.merge([phone], calls: [1]) }
        #expect(throws: PhoneError.invalidArgument) { try bridge.focus(stranger, call: 1) }
        #expect(throws: PhoneError.invalidArgument) { try bridge.hold(stranger, call: 1) }
        #expect(throws: PhoneError.invalidArgument) { try bridge.split(stranger, call: 1) }
        #expect(throws: PhoneError.invalidArgument) { try bridge.merge([phone, stranger], calls: [1, 1]) }

        await phone.stop()
        await stranger.stop()
        try await bridge.stop()
    }

    /// R12 on the real library: a phone that has been stopped is `stopped` to every routing command, and the
    /// Bridge is never given its pointer; a stop racing the commands changes nothing about that.
    @Test(.enabled(if: server != nil, serverNote))
    func routingWithAPhoneThatWasStoppedIsStoppedAndNeverAnInvalidPointer() async throws {
        let server = try #require(server)
        let (userA, userB) = bridgeUsers(server)
        let bridge = try BridgeCore(playbackRate: 8000)
        let config = { (user: TestServer.User) in
            CoreConfig(user: user.name, password: user.password, domain: server.host, port: server.port, bridge: bridge.handle)
        }
        let racing = try CoreBridge(config: config(userA))
        let stopped = try CoreBridge(config: config(userB))

        // The stop and a thread of commands at the same time: each answer is the Core's (no call: wrong_state) or stopped.
        let commands = Task.detached { () -> [PhoneError] in
            var errors: [PhoneError] = []
            for _ in 0..<3000 {
                do throws(PhoneError) { try bridge.focus(racing, call: 1) } catch { errors.append(error) }
                do throws(PhoneError) { try bridge.merge([racing], calls: [1]) } catch { errors.append(error) }
            }
            return errors
        }
        await racing.stop()
        let seen = await commands.value
        #expect(!seen.isEmpty)
        let others = seen.filter { $0 != .noSuchCall && $0 != .stopped }
        #expect(others.isEmpty, "answers other than wrong_state and stopped: \(others.prefix(5))")

        await stopped.stop()
        #expect(throws: PhoneError.stopped) { try bridge.focus(stopped, call: 1) }
        #expect(throws: PhoneError.stopped) { try bridge.hold(stopped, call: 1) }
        #expect(throws: PhoneError.stopped) { try bridge.split(stopped, call: 1) }
        #expect(throws: PhoneError.stopped) { try bridge.merge([stopped], calls: [1]) }
        #expect(throws: PhoneError.stopped) { try bridge.merge([racing, stopped], calls: [1, 1]) }
        try await bridge.stop()
    }

    /// A merge that names a phone twice takes that phone's lock once: it answers (the Core counts a repeated leg
    /// once) and never waits for itself. The commands run off the test's thread, with a time limit, so a freeze fails
    /// the test instead of hanging it.
    @Test(.enabled(if: server != nil, serverNote))
    func aMergeThatNamesAPhoneTwiceAnswersAndDoesNotFreeze() async throws {
        let server = try #require(server)
        let (userA, userB) = bridgeUsers(server)
        let bridge = try BridgeCore(playbackRate: 8000)
        let config = { (user: TestServer.User) in
            CoreConfig(user: user.name, password: user.password, domain: server.host, port: server.port, bridge: bridge.handle)
        }
        let a = try CoreBridge(config: config(userA))
        let b = try CoreBridge(config: config(userB))

        final class Answers: @unchecked Sendable {
            private let lock = NSLock()
            private var values: [String: PhoneError?] = [:]
            func set(_ name: String, _ value: PhoneError?) { lock.withLock { values[name] = .some(value) } }
            func get(_ name: String) -> PhoneError?? { lock.withLock { values[name] } }
        }
        let answers = Answers()
        let lists: [(String, [CoreBridge])] = [("aa", [a, a]), ("aba", [a, b, a]), ("abb", [a, b, b])]
        for (name, list) in lists {
            DispatchQueue.global().async {
                do throws(PhoneError) {
                    try bridge.merge(list, calls: list.map { _ in 1 })
                    answers.set(name, nil)
                } catch { answers.set(name, error) }
            }
        }
        var frozen: [String] = []
        for (name, _) in lists {
            var waited = 0
            while answers.get(name) == nil, waited < 300 {
                try await Task.sleep(for: .milliseconds(10))
                waited += 1
            }
            if answers.get(name) == nil { frozen.append(name) }
        }
        #expect(frozen.isEmpty, "these merges never answered: \(frozen)")
        guard frozen.isEmpty else { return }  // the Bridge is locked by a stuck thread: stopping it would hang too
        // No calls: the Core's own answer, as for a list without a repeat.
        for (name, _) in lists { #expect(answers.get(name) == .some(.noSuchCall), "\(name): \(String(describing: answers.get(name)))") }

        await a.stop()
        await b.stop()
        try await bridge.stop()
    }

    /// A speaker handler that is running when `stop` begins and then pushes microphone audio must not wait for the
    /// stop (which waits for the handler): the command is `stopped`, the handler returns, the stop finishes. Held
    /// open at the right point, with a time limit, so a cycle fails the test instead of hanging it.
    @Test
    func aSpeakerHandlerThatPushesAudioWhileTheBridgeStopsDoesNotWaitForTheStop() async throws {
        final class Probe: @unchecked Sendable {
            let entered = DispatchSemaphore(value: 0)
            let release = DispatchSemaphore(value: 0)
            private let lock = NSLock()
            private var first = true
            private var answer: PhoneError??
            func isFirst() -> Bool { lock.withLock { defer { first = false }; return first } }
            func set(_ value: PhoneError?) { lock.withLock { answer = .some(value) } }
            var pushed: PhoneError?? { lock.withLock { answer } }
        }
        let probe = Probe()
        let bridge = try BridgeCore(playbackRate: 8000, toneHz: 1000)
        bridge.onAudio = { [unowned bridge] _, _ in
            guard probe.isFirst() else { return }
            probe.entered.signal()
            _ = probe.release.wait(timeout: .now() + 10)  // held open until stop is running
            guard let format = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 8000, channels: 1, interleaved: true),
                let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 160)
            else { return }
            buffer.frameLength = 160
            do throws(PhoneError) {
                try bridge.pushAudio(buffer)
                probe.set(nil)
            } catch { probe.set(error) }
        }
        let inHandler = await withCheckedContinuation { (done: CheckedContinuation<Bool, Never>) in
            DispatchQueue.global().async { done.resume(returning: probe.entered.wait(timeout: .now() + 5) == .success) }
        }
        try #require(inHandler, "the Bridge gave no speaker audio")

        final class Result: @unchecked Sendable {
            private let lock = NSLock()
            private var value: PhoneError??
            func set(_ new: PhoneError?) { lock.withLock { value = .some(new) } }
            var current: PhoneError?? { lock.withLock { value } }
        }
        let stopped = Result()
        Task.detached {
            do throws(PhoneError) {
                try await bridge.stop()
                stopped.set(nil)
            } catch { stopped.set(error) }
        }
        try await Task.sleep(for: .milliseconds(300))  // the stop is now inside the Core, waiting for the handler
        probe.release.signal()

        var waited = 0
        while stopped.current == nil, waited < 300 {
            try await Task.sleep(for: .milliseconds(10))
            waited += 1
        }
        #expect(stopped.current != nil, "stop never returned: the handler's pushAudio waits for it")
        #expect(stopped.current == .some(nil), "stop answered \(String(describing: stopped.current))")
        #expect(probe.pushed == .some(.stopped), "pushAudio in the handler answered \(String(describing: probe.pushed))")
    }

    /// A refused stop (a phone still runs) leaves the Bridge usable and the stop can be tried again.
    @Test(.enabled(if: server != nil, serverNote))
    func aRefusedBridgeStopLeavesTheBridgeUsableAndRetryable() async throws {
        let server = try #require(server)
        let (userA, _) = bridgeUsers(server)
        let bridge = try BridgeCore(playbackRate: 8000)
        let phone = try CoreBridge(
            config: CoreConfig(user: userA.name, password: userA.password, domain: server.host, port: server.port, bridge: bridge.handle))
        await #expect(throws: PhoneError.wrongState) { try await bridge.stop() }
        #expect(bridge.handle != nil)
        #expect(throws: PhoneError.noSuchCall) { try bridge.focus(phone, call: 1) }  // the Core answers: it is not stopped
        await phone.stop()
        try await bridge.stop()
        #expect(bridge.handle == nil)
        #expect(throws: PhoneError.stopped) { try bridge.focus(phone, call: 1) }
        await #expect(throws: PhoneError.stopped) { try await bridge.stop() }
    }

    /// `close` waits for the command that is running: held open here, deterministic.
    @Test
    func aGateCloseWaitsForTheCommandRunningAndRefusesTheNextOne() async throws {
        final class Flag: @unchecked Sendable {
            private let lock = NSLock()
            private var value = false
            func set() { lock.withLock { value = true } }
            var isSet: Bool { lock.withLock { value } }
        }
        let gate = Gate<Int>(7)
        let entered = Flag()
        let release = DispatchSemaphore(value: 0)
        let closed = Flag()
        DispatchQueue.global().async { _ = gate.run { _ in entered.set(); release.wait() } }
        for _ in 0..<500 where !entered.isSet { try await Task.sleep(for: .milliseconds(10)) }
        #expect(entered.isSet)
        DispatchQueue.global().async {
            #expect(gate.close() == 7)
            closed.set()
        }
        try await Task.sleep(for: .milliseconds(200))
        #expect(!closed.isSet, "close returned while a command was running")
        #expect(gate.run { $0 } == nil, "a command started on a closing gate")
        #expect(gate.current == nil)
        release.signal()
        for _ in 0..<200 where !closed.isSet { try await Task.sleep(for: .milliseconds(10)) }
        #expect(closed.isSet, "close never returned after the command ended")
    }

    /// The real `CoreBridge.modeSink` puts the mode into the queue the phone reads, after what came before it.
    @Test(.enabled(if: server != nil, serverNote))
    func aModeDeliveredToARealPhoneIsInItsQueue() async throws {
        let server = try #require(server)
        let (userA, _) = bridgeUsers(server)
        let bridge = try BridgeCore(playbackRate: 8000)
        let phone = try CoreBridge(
            config: CoreConfig(user: userA.name, password: userA.password, domain: server.host, port: server.port, bridge: bridge.handle))
        phone.modeSink(.merged)
        final class Got: @unchecked Sendable {
            private let lock = NSLock()
            private var value: LegMode?
            func set(_ mode: LegMode) { lock.withLock { value = mode } }
            var mode: LegMode? { lock.withLock { value } }
        }
        let got = Got()
        let reading = Task {
            for await input in phone.inputs { if case .mode(let mode) = input { got.set(mode); return } }
        }
        for _ in 0..<300 where got.mode == nil { try await Task.sleep(for: .milliseconds(10)) }
        reading.cancel()
        #expect(got.mode == .merged, "the mode never reached the phone's queue")
        await phone.stop()
        try await bridge.stop()
    }
}
