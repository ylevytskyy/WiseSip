#if canImport(WiseSip)
import WiseSip // Only in ios/Tests: in the pod the SDK's sources are part of this module.
#endif

/// The id of a call that is unique across the `Accounts`: Swift call ids are per phone, so it is `<PhoneId>/<core id>`.
@MainActor func callID(_ phone: String, _ call: Call) -> String { "\(phone)/\(call.id)" }

func modeName(_ mode: Accounts.Mode) -> String {
    switch mode {
    case .idle: "idle"
    case .held: "held"
    case .private: "private"
    case .merged: "merged"
    }
}

func pathName(_ path: Call.MediaPath) -> String {
    switch path {
    case .normal: "normal"
    case .interrupted: "interrupted"
    case .failed: "failed"
    }
}

func endKindName(_ kind: CallEnd.Kind) -> String {
    switch kind {
    case .localHangup: "localHangup"
    case .remoteHangup: "remoteHangup"
    case .declined: "declined"
    case .busy: "busy"
    case .notFound: "notFound"
    case .rejected: "rejected"
    case .noAnswer: "noAnswer"
    case .cancelled: "cancelled"
    case .missed: "missed"
    case .localDeclined: "localDeclined"
    case .network: "network"
    case .media: "media"
    case .invalidTarget: "invalidTarget"
    case .mediaTimeout: "mediaTimeout"
    case .sessionExpired: "sessionExpired"
    case .noAck: "noAck"
    case .registrationLost: "registrationLost"
    case .phoneStopped: "phoneStopped"
    case .unknown: "unknown"
    }
}

/// The snapshot of a call that every call event carries (`CallInfo` of the TypeScript interface).
@MainActor func callInfo(_ phone: String, _ call: Call) -> [String: Any] {
    var out: [String: Any] = [
        "id": callID(phone, call), "account": phone,
        "direction": call.direction == .incoming ? "incoming" : "outgoing",
        "remote": call.remote, "sipCallId": call.sipCallID,
        "hasVideo": call.hasVideo, "isOnHold": call.isOnHold, "isRemoteOnHold": call.isRemoteOnHold,
        "mode": modeName(call.mode), "audioPath": pathName(call.audioPath), "videoPath": pathName(call.videoPath),
    ]
    switch call.state {
    case .calling: out["state"] = "calling"
    case .ringing: out["state"] = "ringing"
    case .incoming: out["state"] = "incoming"
    case .active: out["state"] = "active"
    case .ended(let end):
        out["state"] = "ended"
        var e: [String: Any] = ["kind": endKindName(end.kind), "reason": end.reason, "report": end.report]
        if let status = end.sipStatus { e["sipStatus"] = status }
        out["end"] = e
    }
    return out
}
