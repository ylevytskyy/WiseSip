import Foundation
import Observation

/// One call of a `Phone`. **Keep the `Phone` (or the `Accounts`) as well, for as long as you want the call:** a call does not
/// keep its phone. Without it the call stays up at the far end for as long as you keep the `Call`, but your microphone,
/// speaker and camera are off, and the `Call` shows no change any more (`state`, `connected()` and `ended()` wait for
/// ever); it can still be hung up.
@MainActor @Observable public final class Call: Identifiable {
    public enum State: Sendable, Equatable { case calling, ringing, incoming, active, ended(CallEnd) }
    public enum Direction: Sendable, Equatable { case outgoing, incoming }
    /// The way of a call's audio or video, for an account with ICE.
    public enum MediaPath: Sendable, Equatable {
        /// Nothing is known to be wrong: there is a way, it is still looked for, or the call goes without ICE.
        case normal
        /// The far end has not answered for 15 s: what is sent may be lost. After 30 s without an answer the phone stops
        /// sending the stream for good; a call none of whose streams has a way then ends with `.mediaTimeout`.
        case interrupted
        /// No way was found in 15 s. The phone looks for about 25 s more, but a call in which nothing is heard ends with
        /// `.mediaTimeout` 30 s after the answer.
        case failed
    }

    public let id: UInt64
    public let direction: Direction
    /// Who is at the other end; the dialled target until the Core's snapshot says more.
    public private(set) var remote: String
    /// The Call-ID header of the call's INVITE; empty until the Core's first snapshot of the call.
    public private(set) var sipCallID: String
    public private(set) var state: State
    public private(set) var hasVideo: Bool
    public private(set) var isOnHold = false
    public private(set) var isRemoteOnHold = false
    /// The way of the audio; `.normal` again when there is one after an interruption or a failure.
    public private(set) var audioPath = MediaPath.normal
    /// The same for the pictures, which have a way of their own.
    public private(set) var videoPath = MediaPath.normal
    /// The account of the phone this call belongs to; nil for a phone on a fake Core.
    public let account: Phone.Account?
    /// What the Bridge does with this call's audio; `.idle` for a call that is not active and for a phone that
    /// belongs to no `Accounts`.
    public internal(set) var mode: Accounts.Mode = .idle

    /// The remote pictures from now on, newest wins; finished when the call ends. Every access is a stream of
    /// its own, so a consumer that stops (a `VideoView` that goes away) does not end it for the next.
    public nonisolated var videoFrames: AsyncStream<VideoFrame> { videoSink.stream() }

    /// The phone this call belongs to, for the views that need its mute, camera and preview.
    @ObservationIgnored package weak var phone: Phone?
    /// The `Accounts` the call's phone was made by (not retained: it is how a call of a phone that is gone is told from a
    /// call of no `Accounts` at all).
    @ObservationIgnored package weak var owner: Accounts?
    /// A phone that only lives as long as this call: the one of a preview call.
    @ObservationIgnored var ownedPhone: Phone?

    @ObservationIgnored private let core: any CoreBridging
    /// Where the phone's media router yields this call's pictures (from the Core's video thread).
    @ObservationIgnored nonisolated let videoSink = VideoFanOut()
    @ObservationIgnored private let waiters = Waiters()
    @ObservationIgnored private var wasActive = false
    /// How often the Core reported that a hold or resume was refused (hold-failed); a system screen that waits for
    /// the flag to change watches it.
    package private(set) var holdFailures = 0

    /// When the call became active; nil before.
    package private(set) var activeSince: Date?

    init(
        id: UInt64, direction: Direction, remote: String, sipCallID: String = "", state: State, hasVideo: Bool,
        core: any CoreBridging, account: Phone.Account? = nil
    ) {
        self.account = account
        self.id = id
        self.direction = direction
        self.remote = remote
        self.sipCallID = sipCallID
        self.state = state
        self.hasVideo = hasVideo
        self.core = core
    }

    // MARK: Commands

    public func answer(video: Bool = true) throws(PhoneError) { try core.answer(call: id, video: video) }
    public func decline() throws(PhoneError) { try core.decline(call: id) }
    public func hangUp() throws(PhoneError) { try core.hangUp(call: id) }
    public func hold() throws(PhoneError) { try core.hold(call: id) }
    public func resume() throws(PhoneError) { try core.resume(call: id) }
    public func sendDTMF(_ digits: String) throws(PhoneError) { try core.sendDTMF(call: id, digits: digits) }
    public func stats() async -> CallStats? { await core.stats(call: id) }

    // MARK: Waiting

    /// Returns once the call is active (also when it was and has ended since); throws `CallFailure` when it
    /// ends first and `CancellationError` when the waiting task is cancelled.
    public func connected() async throws {
        while true {
            if wasActive { return }
            if case .ended(let end) = state { throw CallFailure(end: end) }
            try await waiters.wait()
        }
    }

    /// The end of the call; returns at once for a call that is over. Throws `CancellationError` when the
    /// waiting task is cancelled.
    public func ended() async throws -> CallEnd {
        while true {
            if case .ended(let end) = state { return end }
            try await waiters.wait()
        }
    }

    // MARK: From the Core

    /// The Core refused a hold or a resume.
    func holdFailed() {
        holdFailures += 1
        waiters.wakeAll()
    }

    /// What the Core said about the way of one stream; a change of another kind says nothing about it.
    func pathChanged(_ change: CoreCallChange, of stream: CoreStream) {
        let next: MediaPath
        switch change {
        case .iceInterrupted: next = .interrupted
        case .iceFailed: next = .failed
        case .iceRestored: next = .normal
        default: return
        }
        switch stream {
        case .audio: audioPath = next
        case .video: videoPath = next
        case .unknown: break
        }
    }

    /// Takes what the Core says the call is now.
    func apply(_ info: CoreCallInfo) {
        if !info.remote.isEmpty, remote != info.remote { remote = info.remote }
        if !info.sipCallID.isEmpty, sipCallID != info.sipCallID { sipCallID = info.sipCallID }
        if hasVideo != info.video { hasVideo = info.video }
        if isOnHold != info.held { isOnHold = info.held }
        if isRemoteOnHold != info.remoteHeld { isRemoteOnHold = info.remoteHeld }
        let next: State? =
            switch info.state {
            case .calling: .calling
            case .ringing: .ringing
            case .incoming: .incoming
            case .active: .active
            case .ended: .ended(CallEnd(info))
            case .unknown: nil
            }
        if let next, next != state { state = next }
        if state == .active, !wasActive {
            wasActive = true
            activeSince = Date()
        }
        if case .ended = state { videoSink.finish() }
        waiters.wakeAll()
    }
}
