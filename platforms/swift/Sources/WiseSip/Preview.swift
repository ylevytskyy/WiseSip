import AVFoundation
import CWiseSip
import CoreVideo

/// A core that does nothing: it accepts every command, sends no event and takes no media.
private final class IdleCore: CoreBridging, @unchecked Sendable {
    let events: AsyncStream<CoreEvent> = AsyncStream { _ in }
    var onAudio: CoreAudioHandler?
    var onVideo: CoreVideoHandler?
    func dial(_ target: String, video: Bool) throws(PhoneError) -> UInt64 { 1 }
    func answer(call: UInt64, video: Bool) throws(PhoneError) {}
    func decline(call: UInt64) throws(PhoneError) {}
    func hangUp(call: UInt64) throws(PhoneError) {}
    func hold(call: UInt64) throws(PhoneError) {}
    func resume(call: UInt64) throws(PhoneError) {}
    func sendDTMF(call: UInt64, digits: String) throws(PhoneError) {}
    func setMuted(_ muted: Bool) throws(PhoneError) {}
    func setCameraEnabled(_ enabled: Bool) throws(PhoneError) {}
    func setInputs(audio: CoreAudioInput, video: CoreVideoInput) {}
    func stats(call: UInt64) async -> CallStats? { nil }
    func stop() async {}
}

extension Phone {
    /// A phone for SwiftUI previews and tests: it has no network and no device, and accepts every command.
    public static func preview(isMuted: Bool = false, isCameraEnabled: Bool = true) -> Phone {
        let phone = Phone(core: IdleCore(), media: .custom)
        phone.isMuted = isMuted
        phone.isCameraEnabled = isCameraEnabled
        return phone
    }
}

extension Call {
    /// A call for SwiftUI previews and tests, in the state given; commands do nothing.
    public static func preview(
        state: State = .active, remote: String = "1023", direction: Direction = .outgoing, hasVideo: Bool = true,
        isOnHold: Bool = false, isRemoteOnHold: Bool = false
    ) -> Call {
        let call = Call(
            id: 1, direction: direction, remote: remote, state: state, hasVideo: hasVideo, core: IdleCore())
        var info = CoreCallInfo(WsCallInfo())
        info.id = 1
        info.remote = remote
        info.video = hasVideo
        info.held = isOnHold
        info.remoteHeld = isRemoteOnHold
        info.direction = direction == .incoming ? .incoming : .outgoing
        switch state {
        case .calling: info.state = .calling
        case .ringing: info.state = .ringing
        case .incoming: info.state = .incoming
        case .active: info.state = .active
        case .ended(let end):
            info.state = .ended
            info.sipStatus = end.sipStatus
            info.reason = end.reason
            info.report = end.report
            info.end = CoreEndKind(end.kind)
        }
        call.apply(info)
        let phone = Phone.preview()
        call.phone = phone
        call.ownedPhone = phone
        return call
    }
}

extension CoreEndKind {
    fileprivate init(_ kind: CallEnd.Kind) {
        switch kind {
        case .localHangup: self = .localHangup
        case .remoteHangup: self = .remoteHangup
        case .declined: self = .declined
        case .busy: self = .busy
        case .notFound: self = .notFound
        case .rejected: self = .rejected
        case .noAnswer: self = .noAnswer
        case .cancelled: self = .cancelled
        case .missed: self = .missed
        case .localDeclined: self = .localDeclined
        case .network: self = .network
        case .media: self = .media
        case .invalidTarget: self = .invalidTarget
        case .mediaTimeout: self = .mediaTimeout
        case .sessionExpired: self = .sessionExpired
        case .noAck: self = .noAck
        case .registrationLost: self = .registrationLost
        case .phoneStopped: self = .phoneStopped
        case .unknown(let raw): self = .unknown(raw)
        }
    }
}
