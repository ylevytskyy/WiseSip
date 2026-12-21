#if os(iOS)
import CWiseSip
import Foundation

@testable import WiseSip

/// A `CoreBridging` whose events a test sends by hand and whose commands are recorded (a small copy of the one in WiseSipTests).
final class FakeCore: CoreBridging, @unchecked Sendable {
    enum Command: Equatable {
        case dial(String, video: Bool)
        case answer(UInt64, video: Bool)
        case hangUp(UInt64)
        case hold(UInt64)
        case resume(UInt64)
        case dtmf(UInt64, String)
        case muted(Bool)
    }

    let events: AsyncStream<CoreEvent>
    private let continuation: AsyncStream<CoreEvent>.Continuation
    private let lock = NSLock()
    private var log: [Command] = []
    private var refusal: PhoneError?
    var onAudio: CoreAudioHandler?
    var onVideo: CoreVideoHandler?

    init() { (events, continuation) = AsyncStream.makeStream() }

    var commands: [Command] { lock.withLock { log } }
    func refuseCommands(with error: PhoneError?) { lock.withLock { refusal = error } }
    func send(_ event: CoreEvent) { continuation.yield(event) }

    private func record(_ command: Command) throws(PhoneError) {
        let error: PhoneError? = lock.withLock {
            log.append(command)
            return refusal
        }
        if let error { throw error }
    }

    func dial(_ target: String, video: Bool) throws(PhoneError) -> UInt64 {
        try record(.dial(target, video: video))
        return 1
    }

    func answer(call: UInt64, video: Bool) throws(PhoneError) { try record(.answer(call, video: video)) }
    func decline(call: UInt64) throws(PhoneError) {}
    func hangUp(call: UInt64) throws(PhoneError) { try record(.hangUp(call)) }
    func hold(call: UInt64) throws(PhoneError) { try record(.hold(call)) }
    func resume(call: UInt64) throws(PhoneError) { try record(.resume(call)) }
    func sendDTMF(call: UInt64, digits: String) throws(PhoneError) { try record(.dtmf(call, digits)) }
    func setMuted(_ muted: Bool) throws(PhoneError) { try record(.muted(muted)) }
    func setCameraEnabled(_ enabled: Bool) throws(PhoneError) {}
    func setInputs(audio: CoreAudioInput, video: CoreVideoInput) {}
    func stats(call: UInt64) async -> CallStats? { nil }
    func stop() async { continuation.finish() }
}

extension CoreCallInfo {
    static func fake(
        id: UInt64, direction: CoreDirection, state: CoreCallState, video: Bool = true, held: Bool = false,
        answered: Bool = false, end: CoreEndKind? = nil, remote: String = "1002"
    ) -> CoreCallInfo {
        var info = CoreCallInfo(WsCallInfo())
        info.id = id
        info.direction = direction
        info.state = state
        info.video = video
        info.held = held
        info.answered = answered
        info.end = end
        info.remote = remote
        info.sipCallID = "abc@host"
        return info
    }
}

extension CoreEvent {
    static func call(_ change: CoreCallChange, _ info: CoreCallInfo) -> CoreEvent {
        CoreEvent(
            kind: .call, change: change, registration: CoreRegistration(state: .registered, expires: 300), call: info)
    }
}
#endif
