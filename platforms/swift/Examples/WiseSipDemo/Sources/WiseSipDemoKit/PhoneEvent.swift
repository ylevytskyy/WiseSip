/// Why an answered call ended.
public enum EndReason: Sendable, Equatable {
    case localHangUp
    case remoteHangUp
    case other
}

/// What happened to the phone or to a call, as the sample's status, history and event log tell it. The app builds
/// these from what `Phone.registration` and the `Call`s say; they are not the SDK's.
public enum PhoneEvent: Sendable, Equatable {
    case registered(expires: Int)
    case registrationFailed(status: Int?, reason: String)
    case registrationLost(reason: String)
    case calling(target: String, video: Bool)
    case ringing
    case incoming(from: String, video: Bool)
    case answered(video: Bool)
    case held
    case resumed
    case remoteHold
    case remoteResume
    case holdFailed(status: Int)
    case cancelled(from: String)
    case failed(status: Int?, reason: String)
    case ended(reason: EndReason, report: String)
    case stopped
    case unknown(kind: Int, status: Int, text: String)
}
