import CWiseSip
import Foundation
import Testing
@testable import WiseSip

private let server = TestServer.current
private let serverNote: Comment = "run through scripts/with-testproxy.sh to set WISESIP_TEST_SERVER"

/// Collects the events and media callbacks of one bridge, read on a task of its own.
private final class Recorder: @unchecked Sendable {
    private let lock = NSLock()
    private var seen: [CoreEvent] = []
    private var finishedStream = false
    private var audioCalls = 0
    private var videoCalls = 0
    private var consumer: Task<Void, Never>?
    let bridge: CoreBridge

    init(user: TestServer.User, server: TestServer) throws {
        bridge = try CoreBridge(
            config: CoreConfig(user: user.name, password: user.password, domain: server.host, port: server.port))
        bridge.onAudio = { [self] _, _, _ in lock.withLock { audioCalls += 1 } }
        bridge.onVideo = { [self] _, _ in lock.withLock { videoCalls += 1 } }
        let events = bridge.events
        consumer = Task { [self] in
            for await event in events { lock.withLock { seen.append(event) } }
            lock.withLock { finishedStream = true }
        }
    }

    var events: [CoreEvent] { lock.withLock { seen } }
    var streamFinished: Bool { lock.withLock { finishedStream } }
    var audioCallbacks: Int { lock.withLock { audioCalls } }
    var videoCallbacks: Int { lock.withLock { videoCalls } }

    func waitUntil(timeout: Double = 15, _ condition: () -> Bool) async -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if condition() { return true }
            try? await Task.sleep(for: .milliseconds(25))
        }
        return condition()
    }

    func waitForEvent(timeout: Double = 15, _ match: @escaping (CoreEvent) -> Bool) async -> CoreEvent? {
        _ = await waitUntil(timeout: timeout) { events.contains(where: match) }
        return events.first(where: match)
    }

    func waitForRegistered() async -> Bool {
        await waitForEvent { $0.kind == .registration && $0.registration.state == .registered } != nil
    }

    /// The call events of `change`, in order.
    func calls(_ change: CoreCallChange) -> [CoreCallInfo] {
        events.filter { $0.change == change }.compactMap(\.call)
    }
}

@Suite(.serialized) struct CoreBridgeTests {
    @Test("the message and E2E event kinds 4 to 14 are named and copy every field, a NULL pointer becoming nil")
    func messageEventsAreCopied() {
        let kinds: [(Int32, CoreEventKind)] = [
            (4, .messageSent), (5, .messageFailed), (6, .messageReceived), (7, .e2eText), (8, .e2eSent),
            (9, .e2eDelivered), (10, .e2eFailed), (11, .e2eTrusted), (12, .e2eKeyChanged),
            (13, .e2eUndecryptable), (14, .e2eStateChanged),
        ]
        var registration = WsRegistration()
        let bytes: [UInt8] = [0x00, 0xFF, 0x41, 0x00, 0x7F]
        for (raw, kind) in kinds {
            var event = WsEvent()
            event.kind = raw
            withUnsafePointer(to: &registration) { registrationPointer in
                event.registration = registrationPointer
                // Every pointer is valid for the callback only: the copy is made inside the closures.
                "from-\(raw)@host".withCString { from in
                "name \(raw)".withCString { name in
                "text/plain; n=\(raw)".withCString { type in
                "Tue, 01 Dec 2026 10:00:\(raw) +0000".withCString { date in
                "reason \(raw)".withCString { reason in
                "12345 67890 \(raw)".withCString { safety in
                bytes.withUnsafeBufferPointer { body in
                    event.message_id = UInt64(raw) << 40 | 7
                    event.from = from
                    event.display_name = name
                    event.content_type = type
                    event.body = body.baseAddress
                    event.body_len = body.count
                    event.date = date
                    event.message_status = 200 + raw
                    event.message_reason = reason
                    event.safety_number = safety
                    let copy = CoreEvent(event)
                    #expect(copy.kind == kind, "kind \(raw)")
                    #expect(copy.messageID == UInt64(raw) << 40 | 7, "kind \(raw)")
                    #expect(copy.from == "from-\(raw)@host", "kind \(raw)")
                    #expect(copy.displayName == "name \(raw)", "kind \(raw)")
                    #expect(copy.contentType == "text/plain; n=\(raw)", "kind \(raw)")
                    #expect(copy.body == Data(bytes), "kind \(raw)")
                    #expect(copy.date == "Tue, 01 Dec 2026 10:00:\(raw) +0000", "kind \(raw)")
                    #expect(copy.messageStatus == Int(200 + raw), "kind \(raw)")
                    #expect(copy.messageReason == "reason \(raw)", "kind \(raw)")
                    #expect(copy.safetyNumber == "12345 67890 \(raw)", "kind \(raw)")
                    #expect(copy.call == nil && copy.change == nil, "kind \(raw)")
                }}}}}}}
                // The same event with every pointer NULL: each optional field is nil.
                event.from = nil
                event.display_name = nil
                event.content_type = nil
                event.body = nil
                event.body_len = 0
                event.date = nil
                event.message_reason = nil
                event.safety_number = nil
                let bare = CoreEvent(event)
                #expect(bare.kind == kind, "kind \(raw) with NULL pointers")
                #expect(bare.from == nil && bare.displayName == nil && bare.contentType == nil, "kind \(raw)")
                #expect(bare.body == nil && bare.date == nil, "kind \(raw)")
                #expect(bare.messageReason == nil && bare.safetyNumber == nil, "kind \(raw)")
            }
        }
    }

    @Test("the status numbers of the header become the command errors")
    func statusMapping() {
        #expect(PhoneError(status: 0) == nil)
        let table: [(Int32, PhoneError)] = [
            (1, .invalidArgument), (2, .stopped), (3, .notRegistered), (4, .busy), (5, .noSuchCall),
            (6, .wrongState), (7, .unsupported), (8, .inCallback), (999, .unsupported),
        ]
        for (status, error) in table { #expect(PhoneError(status: status) == error, "status \(status)") }
    }

    @Test(.enabled(if: server != nil, serverNote))
    func startRegistersAndStopFinishesTheStream() async throws {
        let server = try #require(server)
        let recorder = try Recorder(user: server.a, server: server)

        #expect(await recorder.waitForRegistered(), "never registered: \(recorder.events)")
        let beforeStop = recorder.events
        #expect(!beforeStop.isEmpty && beforeStop.allSatisfy { $0.kind == .registration })
        #expect(beforeStop.last?.registration.state == .registered)
        #expect(beforeStop.last?.registration.expires ?? 0 > 0)

        await recorder.bridge.stop()
        #expect(await recorder.waitUntil { recorder.streamFinished }, "the stream did not finish")
        let events = recorder.events
        #expect(events.last?.kind == .stopped)
        #expect(events.filter { $0.kind == .stopped }.count == 1)
    }

    @Test(.enabled(if: server != nil, serverNote))
    func aCallBetweenTwoBridges() async throws {
        let server = try #require(server)
        let a = try Recorder(user: server.a, server: server)
        let b = try Recorder(user: server.b, server: server)
        a.bridge.setInputs(audio: .tone, video: .synthetic)
        b.bridge.setInputs(audio: .tone, video: .synthetic)
        #expect(await a.waitForRegistered())
        #expect(await b.waitForRegistered())

        let id = try a.bridge.dial(server.b.name, video: true)
        #expect(id != 0)
        let incoming = await b.waitForEvent { $0.change == .created }
        let bID = try #require(incoming?.call?.id)
        try b.bridge.answer(call: bID, video: true)

        #expect(await a.waitForEvent { $0.change == .answered } != nil)
        #expect(await b.waitForEvent { $0.change == .answered } != nil)
        #expect(
            await a.waitUntil { a.videoCallbacks > 0 && a.audioCallbacks > 0 },
            "media callbacks: video \(a.videoCallbacks), audio \(a.audioCallbacks)")
        let stats = try #require(await a.bridge.stats(call: id), "no stats for an answered call")
        #expect(stats.hasVideo && stats.audioRtpSent > 0)
        try a.bridge.hangUp(call: id)
        #expect(await a.waitForEvent { $0.change == .ended } != nil)
        #expect(await b.waitForEvent { $0.change == .ended } != nil)

        // The changes of the call, in order: created, answered, ended (ringing may come between).
        let order: Set<CoreCallChange> = [.created, .answered, .ended]
        #expect(a.events.compactMap(\.change).filter(order.contains) == [.created, .answered, .ended])
        #expect(b.events.compactMap(\.change).filter(order.contains) == [.created, .answered, .ended])

        let aCreated = try #require(a.calls(.created).first)
        #expect(aCreated.id == id)
        #expect(aCreated.direction == .outgoing && aCreated.state == .calling && aCreated.video)
        #expect(aCreated.end == nil && !aCreated.answered)
        let aAnswered = try #require(a.calls(.answered).first)
        #expect(aAnswered.state == .active && aAnswered.video && aAnswered.answered && !aAnswered.held)
        let aEnded = try #require(a.calls(.ended).first)
        #expect(aEnded.state == .ended && aEnded.end == .localHangup && aEnded.answered)

        let bCreated = try #require(b.calls(.created).first)
        #expect(bCreated.direction == .incoming && bCreated.state == .incoming && bCreated.video)
        #expect(bCreated.remote.contains(server.a.name))
        let bAnswered = try #require(b.calls(.answered).first)
        #expect(bAnswered.state == .active && bAnswered.video && bAnswered.answered)
        let bEnded = try #require(b.calls(.ended).first)
        #expect(bEnded.state == .ended && bEnded.end == .remoteHangup && bEnded.answered)

        await a.bridge.stop()
        await b.bridge.stop()
    }

    @Test(.enabled(if: server != nil, serverNote))
    func noSuchCallAndTwoStopsAtOnce() async throws {
        let server = try #require(server)
        let recorder = try Recorder(user: server.a, server: server)
        let bridge = recorder.bridge

        #expect(throws: PhoneError.noSuchCall) { try bridge.answer(call: 7) }
        #expect(throws: PhoneError.noSuchCall) { try bridge.hangUp(call: 7) }
        #expect(await bridge.stats(call: 7) == nil)

        await withTaskGroup(of: Void.self) { group in
            group.addTask { await bridge.stop() }
            group.addTask { await bridge.stop() }
        }
        await bridge.stop()
        #expect(await recorder.waitUntil { recorder.streamFinished })
        #expect(recorder.events.last?.kind == .stopped)
        #expect(throws: PhoneError.stopped) { try bridge.answer(call: 7) }
        #expect(throws: PhoneError.stopped) { _ = try bridge.dial("1000", video: false) }
    }

    /// Debt T13: a media handler that takes its time holds `stop` until it returns, then `stop` ends.
    @Test(.enabled(if: server != nil, serverNote))
    func aSlowMediaHandlerDelaysStopButDoesNotBlockItForEver() async throws {
        let server = try #require(server)
        let a = try Recorder(user: server.a, server: server)
        let b = try Recorder(user: server.b, server: server)
        a.bridge.setInputs(audio: .tone, video: .synthetic)
        b.bridge.setInputs(audio: .tone, video: .synthetic)
        #expect(await a.waitForRegistered())
        #expect(await b.waitForRegistered())
        let id = try a.bridge.dial(server.b.name, video: true)
        let bID = try #require(await b.waitForEvent { $0.change == .created }?.call?.id)
        try b.bridge.answer(call: bID)
        #expect(await a.waitForEvent { $0.change == .answered } != nil)
        a.bridge.onVideo = { _, _ in Thread.sleep(forTimeInterval: 1.5) }
        #expect(await a.waitUntil { a.audioCallbacks > 0 })
        try await Task.sleep(for: .milliseconds(300))

        let started = Date()
        await a.bridge.stop()
        let took = Date().timeIntervalSince(started)
        print("T13: stop with a media handler sleeping 1.5 s took \(took) s")
        #expect(took < 10)
        #expect(await a.waitUntil { a.streamFinished })
        #expect(a.events.last?.kind == .stopped)
        _ = id
        await b.bridge.stop()
    }
}
