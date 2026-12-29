import CWiseSip
import Foundation

// Sendable copies of what the Core reports (WsEvent, WsRegistration, WsCallInfo, WsStats) with
// Swift types. A value the Core numbers and this package does not know is `.unknown(raw)`.

enum CoreEventKind: Sendable, Hashable {
    case registration, call, stopped
    case messageSent, messageFailed, messageReceived
    case e2eText, e2eSent, e2eDelivered, e2eFailed, e2eTrusted, e2eKeyChanged, e2eUndecryptable, e2eStateChanged
    case unknown(Int32)

    init(raw: Int32) {
        switch raw {
        case Int32(WS_EVENT_REGISTRATION): self = .registration
        case Int32(WS_EVENT_CALL): self = .call
        case Int32(WS_EVENT_STOPPED): self = .stopped
        case Int32(WS_EVENT_MESSAGE_SENT): self = .messageSent
        case Int32(WS_EVENT_MESSAGE_FAILED): self = .messageFailed
        case Int32(WS_EVENT_MESSAGE_RECEIVED): self = .messageReceived
        case Int32(WS_EVENT_E2E_TEXT): self = .e2eText
        case Int32(WS_EVENT_E2E_SENT): self = .e2eSent
        case Int32(WS_EVENT_E2E_DELIVERED): self = .e2eDelivered
        case Int32(WS_EVENT_E2E_FAILED): self = .e2eFailed
        case Int32(WS_EVENT_E2E_TRUSTED): self = .e2eTrusted
        case Int32(WS_EVENT_E2E_KEY_CHANGED): self = .e2eKeyChanged
        case Int32(WS_EVENT_E2E_UNDECRYPTABLE): self = .e2eUndecryptable
        case Int32(WS_EVENT_E2E_STATE_CHANGED): self = .e2eStateChanged
        default: self = .unknown(raw)
        }
    }
}

/// What a call event reports. `nil` in a `CoreEvent` for the other kinds.
enum CoreCallChange: Sendable, Hashable {
    case created, ringing, answered, held, resumed, remoteHeld, remoteResumed, holdFailed, ended
    case iceInterrupted, iceFailed, iceRestored
    case unknown(Int32)

    init(raw: Int32) {
        switch raw {
        case Int32(WS_CHANGE_CREATED): self = .created
        case Int32(WS_CHANGE_RINGING): self = .ringing
        case Int32(WS_CHANGE_ANSWERED): self = .answered
        case Int32(WS_CHANGE_HELD): self = .held
        case Int32(WS_CHANGE_RESUMED): self = .resumed
        case Int32(WS_CHANGE_REMOTE_HELD): self = .remoteHeld
        case Int32(WS_CHANGE_REMOTE_RESUMED): self = .remoteResumed
        case Int32(WS_CHANGE_HOLD_FAILED): self = .holdFailed
        case Int32(WS_CHANGE_ENDED): self = .ended
        case Int32(WS_CHANGE_ICE_INTERRUPTED): self = .iceInterrupted
        case Int32(WS_CHANGE_ICE_FAILED): self = .iceFailed
        case Int32(WS_CHANGE_ICE_RESTORED): self = .iceRestored
        default: self = .unknown(raw)
        }
    }
}

/// Which stream of a call an ICE change is about.
enum CoreStream: Sendable, Hashable {
    case audio, video
    case unknown(Int32)

    init?(raw: Int32) {
        switch raw {
        case 0: return nil
        case Int32(WS_STREAM_AUDIO): self = .audio
        case Int32(WS_STREAM_VIDEO): self = .video
        default: self = .unknown(raw)
        }
    }
}

enum CoreRegistrationState: Sendable, Hashable {
    case registering, registered, failed, lost, stopped
    case unknown(Int32)

    init(raw: Int32) {
        switch raw {
        case Int32(WS_REG_REGISTERING): self = .registering
        case Int32(WS_REG_REGISTERED): self = .registered
        case Int32(WS_REG_FAILED): self = .failed
        case Int32(WS_REG_LOST): self = .lost
        case Int32(WS_REG_STOPPED): self = .stopped
        default: self = .unknown(raw)
        }
    }
}

enum CoreDirection: Sendable, Hashable {
    case outgoing, incoming
    case unknown(Int32)

    init(raw: Int32) {
        switch raw {
        case Int32(WS_OUTGOING): self = .outgoing
        case Int32(WS_INCOMING): self = .incoming
        default: self = .unknown(raw)
        }
    }
}

enum CoreCallState: Sendable, Hashable {
    case calling, ringing, incoming, active, ended
    case unknown(Int32)

    init(raw: Int32) {
        switch raw {
        case Int32(WS_CALL_CALLING): self = .calling
        case Int32(WS_CALL_RINGING): self = .ringing
        case Int32(WS_CALL_INCOMING): self = .incoming
        case Int32(WS_CALL_ACTIVE): self = .active
        case Int32(WS_CALL_ENDED): self = .ended
        default: self = .unknown(raw)
        }
    }
}

/// Why a call is over; `nil` in a `CoreCallInfo` while it is not (the Core's 0).
enum CoreEndKind: Sendable, Hashable {
    case localHangup, remoteHangup, declined, busy, notFound, rejected, noAnswer, cancelled, missed
    case localDeclined, network, media, invalidTarget, mediaTimeout, sessionExpired, noAck
    case registrationLost, phoneStopped
    case unknown(Int32)

    init?(raw: Int32) {
        switch raw {
        case 0: return nil
        case Int32(WS_END_LOCAL_HANGUP): self = .localHangup
        case Int32(WS_END_REMOTE_HANGUP): self = .remoteHangup
        case Int32(WS_END_DECLINED): self = .declined
        case Int32(WS_END_BUSY): self = .busy
        case Int32(WS_END_NOT_FOUND): self = .notFound
        case Int32(WS_END_REJECTED): self = .rejected
        case Int32(WS_END_NO_ANSWER): self = .noAnswer
        case Int32(WS_END_CANCELLED): self = .cancelled
        case Int32(WS_END_MISSED): self = .missed
        case Int32(WS_END_LOCAL_DECLINED): self = .localDeclined
        case Int32(WS_END_NETWORK): self = .network
        case Int32(WS_END_MEDIA): self = .media
        case Int32(WS_END_INVALID_TARGET): self = .invalidTarget
        case Int32(WS_END_MEDIA_TIMEOUT): self = .mediaTimeout
        case Int32(WS_END_SESSION_EXPIRED): self = .sessionExpired
        case Int32(WS_END_NO_ACK): self = .noAck
        case Int32(WS_END_REGISTRATION_LOST): self = .registrationLost
        case Int32(WS_END_PHONE_STOPPED): self = .phoneStopped
        default: self = .unknown(raw)
        }
    }
}

struct CoreRegistration: Sendable, Equatable {
    var state: CoreRegistrationState
    /// The registrar's refusal; nil when there is none.
    var sipStatus: Int?
    /// The granted expiry in seconds, when registered.
    var expires: Int
    var reason: String

    init(state: CoreRegistrationState, sipStatus: Int? = nil, expires: Int = 0, reason: String = "") {
        self.state = state
        self.sipStatus = sipStatus
        self.expires = expires
        self.reason = reason
    }

    init(_ raw: WsRegistration) {
        self.init(
            state: CoreRegistrationState(raw: raw.state),
            sipStatus: raw.sip_status == 0 ? nil : Int(raw.sip_status),
            expires: Int(raw.expires_s),
            reason: raw.reason.map { String(cString: $0) } ?? "")
    }
}

struct CoreCallInfo: Sendable, Equatable {
    var id: UInt64
    var direction: CoreDirection
    var state: CoreCallState
    var video: Bool
    var held: Bool
    var remoteHeld: Bool
    var answered: Bool
    var end: CoreEndKind?
    /// The status that ended the call or refused the hold; nil when none.
    var sipStatus: Int?
    var remote: String
    var reason: String
    var report: String
    var sipCallID: String

    init(_ raw: WsCallInfo) {
        id = raw.id
        direction = CoreDirection(raw: raw.direction)
        state = CoreCallState(raw: raw.state)
        video = raw.video != 0
        held = raw.held != 0
        remoteHeld = raw.remote_held != 0
        answered = raw.answered != 0
        end = CoreEndKind(raw: raw.end)
        sipStatus = raw.sip_status == 0 ? nil : Int(raw.sip_status)
        func text(_ pointer: UnsafePointer<CChar>?) -> String { pointer.map { String(cString: $0) } ?? "" }
        remote = text(raw.remote)
        reason = text(raw.reason)
        report = text(raw.report)
        sipCallID = text(raw.sip_call_id)
    }
}

/// One event of the Core: a registration change, a call change, a message or E2E event, or the end of the phone.
struct CoreEvent: Sendable, Equatable {
    var kind: CoreEventKind
    /// `nil` unless `kind` is `.call`.
    var change: CoreCallChange?
    /// The stream an ICE change is about; `nil` for the other changes.
    var stream: CoreStream?
    /// The registration as it was when the event happened.
    var registration: CoreRegistration
    /// The call as it was; `nil` unless `kind` is `.call`.
    var call: CoreCallInfo?
    // The message part and the safety number of WsEvent, copied because the Core's pointers are valid for the callback
    // only. Zero or nil for the kinds that do not use a field; a NULL pointer is nil.
    var messageID: UInt64 = 0
    var from: String?
    var displayName: String?
    var contentType: String?
    /// The raw bytes (E2E_TEXT: UTF-8; E2E_STATE_CHANGED: the sealed state); nil when the pointer is NULL.
    var body: Data?
    var date: String?
    var messageStatus: Int = 0
    var messageReason: String?
    var safetyNumber: String?

    init(kind: CoreEventKind, change: CoreCallChange? = nil, registration: CoreRegistration, call: CoreCallInfo? = nil) {
        self.kind = kind
        self.change = change
        self.registration = registration
        self.call = call
    }

    init(_ raw: WsEvent) {
        kind = CoreEventKind(raw: raw.kind)
        change = kind == .call ? CoreCallChange(raw: raw.change) : nil
        stream = CoreStream(raw: raw.ice_stream)
        registration = raw.registration.map { CoreRegistration($0.pointee) }
            ?? CoreRegistration(state: .unknown(0))
        call = raw.call.map { CoreCallInfo($0.pointee) }
        func text(_ pointer: UnsafePointer<CChar>?) -> String? { pointer.map { String(cString: $0) } }
        messageID = raw.message_id
        from = text(raw.from)
        displayName = text(raw.display_name)
        contentType = text(raw.content_type)
        body = raw.body.map { Data(bytes: $0, count: raw.body_len) }
        date = text(raw.date)
        messageStatus = Int(raw.message_status)
        messageReason = text(raw.message_reason)
        safetyNumber = text(raw.safety_number)
    }
}
