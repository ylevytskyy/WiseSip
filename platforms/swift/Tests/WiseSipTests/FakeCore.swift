import CWiseSip
import Foundation

@testable import WiseSip

/// A `CoreBridging` whose events a test sends by hand and whose commands are recorded.
final class FakeCore: CoreBridging, @unchecked Sendable {
    enum Command: Equatable {
        case dial(String, video: Bool)
        case answer(UInt64, video: Bool)
        case decline(UInt64)
        case hangUp(UInt64)
        case hold(UInt64)
        case resume(UInt64)
        case dtmf(UInt64, String)
        case setInputs(CoreAudioInput, CoreVideoInput)
        case sendMessage(String, contentType: String, body: Data)
        case e2eSendText(String, text: String)
        case e2eAccept(String, safetyNumber: String)
        case e2eReject(String, safetyNumber: String)
        case e2eSafetyNumber(String)
        case e2eExport
        case stop
    }

    /// Events and modes in one queue, as the real Core's callbacks append them.
    let inputs: AsyncStream<CoreInput>
    var events: AsyncStream<CoreEvent> { inputs.eventsOnly }
    private let continuation: AsyncStream<CoreInput>.Continuation
    private let lock = NSLock()
    private var log: [Command] = []
    private var refusal: PhoneError?
    private var nextID: UInt64 = 1
    private var sentIDs: [Data: UInt64] = [:]
    /// The ids of messages the Core has not yet given an outcome for (a test's `send` of one settles it).
    private var openMessageIDs: Set<UInt64> = []
    /// Like the Core, `stop` fails every message still open (status none, "the phone stopped") before it reports the stop.
    var failsOpenMessagesAtStop = true
    private var messageHook: (@Sendable (UInt64) -> Void)?
    /// End-to-end ids come from a counter of their own in the Core (both start at 1), as the real Core does.
    private var nextE2EID: UInt64 = 1
    private var e2eIDs: [String: UInt64] = [:]
    private var openE2EIDs: Set<UInt64> = []
    private var e2eHook: (@Sendable (UInt64) -> Void)?
    /// A refusal for the next end-to-end sends only (the Core's answer to a bad text or peer).
    var e2eRefusal: PhoneError?
    /// Like the Core, the fake knows only the identities a key change told it of (by `send(.e2eKeyChanged…)`): a decision
    /// for any other safety number is `.invalidArgument`, and a decision spends its identity.
    /// Peers are matched by the exact string: the real Core normalises them (`normalise_peer`: a bare `1002` matches
    /// `1002@host`), so a test names a peer the same way in the key change and in the decision.
    private var pendingIdentities: [PendingIdentity] = []
    private struct PendingIdentity: Equatable {
        let peer: String
        let digits: String
    }
    /// The safety numbers of trusted peers, by peer as the test names it (the real Core keeps them in its state).
    private var trustedNumbers: [String: String] = [:]
    /// What `e2eExport` gives.
    var exportedState = Data([0xE2, 0xE2, 0xE2])
    /// Whether each decision call ran on the main thread.
    private var decisionsOnMain: [Bool] = []
    private var decisionHook: (@Sendable () -> Void)?
    private var stopped = false
    var onAudio: CoreAudioHandler?
    var onVideo: CoreVideoHandler?
    /// The name a Bridge knows this phone by; 0 unless a test gives one.
    let phoneKey: UInt

    init(phoneKey: UInt = 0) {
        self.phoneKey = phoneKey
        (inputs, continuation) = AsyncStream.makeStream()
    }

    var commands: [Command] { lock.withLock { log } }

    /// Every command from now on is refused with `error` (nil: accepted again).
    func refuseCommands(with error: PhoneError?) { lock.withLock { refusal = error } }

    func send(_ event: CoreEvent) {
        if event.kind == .messageSent || event.kind == .messageFailed {
            _ = lock.withLock { openMessageIDs.remove(event.messageID) }
        }
        if event.kind == .e2eSent || event.kind == .e2eFailed {
            _ = lock.withLock { openE2EIDs.remove(event.messageID) }
        }
        if event.kind == .e2eKeyChanged, let from = event.from, let number = event.safetyNumber {
            let identity = PendingIdentity(peer: from, digits: Self.digits(number))
            lock.withLock {
                pendingIdentities.removeAll { $0 == identity }
                pendingIdentities.append(identity)
            }
        }
        continuation.yield(.event(event))
    }

    private static func digits(_ number: String) -> String { number.split(whereSeparator: \.isWhitespace).joined() }

    func trust(peer: String, safetyNumber: String) { lock.withLock { trustedNumbers[peer] = safetyNumber } }

    /// Runs on the thread of each `e2eAccept` and `e2eReject`, before it answers.
    func onE2EDecision(_ hook: (@Sendable () -> Void)?) { lock.withLock { decisionHook = hook } }

    /// For each accept or reject so far: did it run on the main thread?
    var decisionsRanOnMain: [Bool] { lock.withLock { decisionsOnMain } }

    var modeSink: @Sendable (LegMode) -> Void {
        let continuation = continuation
        return { continuation.yield(.mode($0)) }
    }

    private func record(_ command: Command) throws(PhoneError) {
        let error: PhoneError? = lock.withLock {
            log.append(command)
            return refusal
        }
        if let error { throw error }
    }

    func dial(_ target: String, video: Bool) throws(PhoneError) -> UInt64 {
        try record(.dial(target, video: video))
        return lock.withLock {
            defer { nextID += 1 }
            return nextID
        }
    }

    func answer(call: UInt64, video: Bool) throws(PhoneError) { try record(.answer(call, video: video)) }
    func decline(call: UInt64) throws(PhoneError) { try record(.decline(call)) }
    func hangUp(call: UInt64) throws(PhoneError) { try record(.hangUp(call)) }
    func hold(call: UInt64) throws(PhoneError) { try record(.hold(call)) }
    func resume(call: UInt64) throws(PhoneError) { try record(.resume(call)) }
    func sendDTMF(call: UInt64, digits: String) throws(PhoneError) { try record(.dtmf(call, digits)) }
    func setMuted(_ muted: Bool) throws(PhoneError) {}
    func setCameraEnabled(_ enabled: Bool) throws(PhoneError) {}

    func setInputs(audio: CoreAudioInput, video: CoreVideoInput) {
        try? record(.setInputs(audio, video))
    }

    func stats(call: UInt64) async -> CallStats? { nil }

    /// Runs on the thread of `sendMessage` with the id it is about to return, so a test can send that message's outcome
    /// before the caller has its id.
    /// The id `sendMessage` gave to a body (tests send distinct bodies).
    func sentMessageID(body: Data) -> UInt64? { lock.withLock { sentIDs[body] } }

    func onSendMessage(_ hook: (@Sendable (UInt64) -> Void)?) { lock.withLock { messageHook = hook } }

    func sendMessage(target: String, contentType: String, body: Data) throws(PhoneError) -> UInt64 {
        try record(.sendMessage(target, contentType: contentType, body: body))
        let (id, hook): (UInt64, (@Sendable (UInt64) -> Void)?) = lock.withLock {
            defer { nextID += 1 }
            sentIDs[body] = nextID
            openMessageIDs.insert(nextID)
            return (nextID, messageHook)
        }
        hook?(id)
        return id
    }

    /// The id `e2eSendText` gave to a text (tests send distinct texts).
    func e2eID(text: String) -> UInt64? { lock.withLock { e2eIDs[text] } }

    func onE2ESend(_ hook: (@Sendable (UInt64) -> Void)?) { lock.withLock { e2eHook = hook } }

    func e2eSendText(to peer: String, text: String) throws(PhoneError) -> UInt64 {
        try record(.e2eSendText(peer, text: text))
        if let error = lock.withLock({ e2eRefusal }) { throw error }
        let (id, hook): (UInt64, (@Sendable (UInt64) -> Void)?) = lock.withLock {
            defer { nextE2EID += 1 }
            e2eIDs[text] = nextE2EID
            openE2EIDs.insert(nextE2EID)
            return (nextE2EID, e2eHook)
        }
        hook?(id)
        return id
    }

    private func decide(_ command: Command, peer: String, number: String) throws(PhoneError) {
        try record(command)
        let hook: (@Sendable () -> Void)? = lock.withLock {
            decisionsOnMain.append(Thread.isMainThread)
            return decisionHook
        }
        hook?()
        let outcome: Result<Void, PhoneError> = lock.withLock {
            if stopped { return .failure(.stopped) }
            let identity = PendingIdentity(peer: peer, digits: Self.digits(number))
            guard let index = pendingIdentities.firstIndex(of: identity) else { return .failure(.invalidArgument) }
            pendingIdentities.remove(at: index)
            return .success(())
        }
        try outcome.get()
    }

    func e2eAccept(peer: String, safetyNumber: String) throws(PhoneError) {
        try decide(.e2eAccept(peer, safetyNumber: safetyNumber), peer: peer, number: safetyNumber)
    }

    func e2eReject(peer: String, safetyNumber: String) throws(PhoneError) {
        try decide(.e2eReject(peer, safetyNumber: safetyNumber), peer: peer, number: safetyNumber)
    }

    func e2eSafetyNumber(for peer: String) throws(PhoneError) -> String {
        try record(.e2eSafetyNumber(peer))
        let outcome: Result<String, PhoneError> = lock.withLock {
            if stopped { return .failure(.stopped) }
            guard let number = trustedNumbers[peer] else { return .failure(.invalidArgument) }
            return .success(number)
        }
        return try outcome.get()
    }

    func e2eExport(startingCapacity: Int) throws(PhoneError) -> Data {
        try record(.e2eExport)
        let outcome: Result<Data, PhoneError> = lock.withLock { stopped ? .failure(.stopped) : .success(exportedState) }
        return try outcome.get()
    }

    /// Like the Core: the stopped event, then the stream ends.
    func stop() async {
        let (open, _): ([UInt64], [UInt64]) = lock.withLock {
            log.append(.stop)
            stopped = true
            defer {
                openMessageIDs = []
                openE2EIDs = []
            }
            // Plain ids are failed by the Core before Stopped. Encrypted ones are not: a text waiting for a key bundle just stays
            // in the engine's queues, so the phone's own `MessageOutcomes.close()` must fail it.
            return failsOpenMessagesAtStop ? (openMessageIDs.sorted(), []) : ([], [])
        }
        for id in open { send(.messageFailed(id: id, status: 0, reason: "the phone stopped")) }
        continuation.yield(.event(CoreEvent(kind: .stopped, registration: CoreRegistration(state: .stopped))))
        continuation.finish()
    }
}

// MARK: Building events

extension CoreCallInfo {
    /// A snapshot; the Core's own constructor takes a C struct, so start from a zeroed one.
    static func fake(
        id: UInt64, direction: CoreDirection, state: CoreCallState, video: Bool = true, held: Bool = false,
        remoteHeld: Bool = false, answered: Bool = false, end: CoreEndKind? = nil, sipStatus: Int? = nil,
        remote: String = "1002", sipCallID: String = "abc@host"
    ) -> CoreCallInfo {
        var info = CoreCallInfo(WsCallInfo())
        info.id = id
        info.direction = direction
        info.state = state
        info.video = video
        info.held = held
        info.remoteHeld = remoteHeld
        info.answered = answered
        info.end = end
        info.sipStatus = sipStatus
        info.remote = remote
        info.sipCallID = sipCallID
        return info
    }
}

extension CoreEvent {
    static func messageSent(id: UInt64, status: Int = 200) -> CoreEvent {
        var event = CoreEvent(kind: .messageSent, registration: CoreRegistration(state: .registered, expires: 300))
        event.messageID = id
        event.messageStatus = status
        return event
    }

    static func messageFailed(id: UInt64, status: Int = 0, reason: String = "") -> CoreEvent {
        var event = CoreEvent(kind: .messageFailed, registration: CoreRegistration(state: .registered, expires: 300))
        event.messageID = id
        event.messageStatus = status
        event.messageReason = reason
        return event
    }

    static func messageReceived(
        from: String = "sip:1002@host", contentType: String = "text/plain; charset=UTF-8", body: Data, displayName: String? = nil
    ) -> CoreEvent {
        var event = CoreEvent(kind: .messageReceived, registration: CoreRegistration(state: .registered, expires: 300))
        event.from = from
        event.contentType = contentType
        event.body = body
        event.displayName = displayName
        return event
    }

    private static func e2e(_ kind: CoreEventKind, id: UInt64 = 0) -> CoreEvent {
        var event = CoreEvent(kind: kind, registration: CoreRegistration(state: .registered, expires: 300))
        event.messageID = id
        return event
    }

    static func e2eSent(id: UInt64, status: Int = 200) -> CoreEvent {
        var event = e2e(.e2eSent, id: id)
        event.messageStatus = status
        return event
    }

    static func e2eFailed(id: UInt64, status: Int = 0, reason: String = "") -> CoreEvent {
        var event = e2e(.e2eFailed, id: id)
        event.messageStatus = status
        event.messageReason = reason
        return event
    }

    static func e2eDelivered(id: UInt64) -> CoreEvent { e2e(.e2eDelivered, id: id) }

    static func e2eTrusted(from: String = "1002@host", safetyNumber: String) -> CoreEvent {
        var event = e2e(.e2eTrusted)
        event.from = from
        event.safetyNumber = safetyNumber
        return event
    }

    static func e2eKeyChanged(from: String = "1002@host", safetyNumber: String) -> CoreEvent {
        var event = e2e(.e2eKeyChanged)
        event.from = from
        event.safetyNumber = safetyNumber
        return event
    }

    static func e2eUndecryptable(from: String = "1002@host") -> CoreEvent {
        var event = e2e(.e2eUndecryptable)
        event.from = from
        return event
    }

    /// `from` as the Core gives it for an encrypted text: `user@host`, not a URI.
    static func e2eText(from: String = "1002@host", senderID: UInt64, text: String) -> CoreEvent {
        var event = e2e(.e2eText, id: senderID)
        event.from = from
        event.body = Data(text.utf8)
        return event
    }

    static func call(_ change: CoreCallChange, _ info: CoreCallInfo, stream: CoreStream? = nil) -> CoreEvent {
        var event = CoreEvent(
            kind: .call, change: change, registration: CoreRegistration(state: .registered, expires: 300), call: info)
        event.stream = stream
        return event
    }

    static func registration(
        _ state: CoreRegistrationState, expires: Int = 0, status: Int? = nil, reason: String = ""
    ) -> CoreEvent {
        CoreEvent(
            kind: .registration,
            registration: CoreRegistration(state: state, sipStatus: status, expires: expires, reason: reason))
    }
}
