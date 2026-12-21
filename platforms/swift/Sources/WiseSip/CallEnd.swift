/// Why a call is over, with what the Core knows about it.
public struct CallEnd: Sendable, Equatable {
    public enum Kind: Sendable, Hashable {
        case localHangup, remoteHangup, declined, busy, notFound, rejected, noAnswer, cancelled, missed
        case localDeclined, network, media, invalidTarget, mediaTimeout, sessionExpired, noAck
        case registrationLost, phoneStopped
        /// A number a newer Core reports and this package does not know.
        case unknown(Int32)
    }

    public var kind: Kind
    /// The status that ended the call; nil when none did.
    public var sipStatus: Int?
    public var reason: String
    public var report: String

    init(kind: Kind, sipStatus: Int? = nil, reason: String = "", report: String = "") {
        self.kind = kind
        self.sipStatus = sipStatus
        self.reason = reason
        self.report = report
    }

    init(_ info: CoreCallInfo) {
        self.init(
            kind: info.end.map(Kind.init) ?? .unknown(0), sipStatus: info.sipStatus, reason: info.reason,
            report: info.report)
    }
}

extension CallEnd.Kind {
    init(_ core: CoreEndKind) {
        switch core {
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

/// What `Call.connected()` throws when the call ends before it is answered.
public struct CallFailure: Error, Sendable, Equatable {
    public let end: CallEnd
}
