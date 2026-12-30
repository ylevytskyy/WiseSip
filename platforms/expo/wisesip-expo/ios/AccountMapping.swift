import Foundation
#if canImport(WiseSip)
import WiseSip // Only in ios/Tests: in the pod the SDK's sources are part of this module.
#endif

func transportName(_ transport: Phone.Transport) -> String {
    switch transport {
    case .udp: "udp"
    case .tcp: "tcp"
    case .tls: "tls"
    }
}

/// `Kind.rawValue` is Swift's name of it (`turnUDP`); JavaScript has `turnUdp`.
func iceServerKindName(_ kind: Phone.ICEServer.Kind) -> String {
    switch kind {
    case .stun: "stun"
    case .turnUDP: "turnUdp"
    case .turnTCP: "turnTcp"
    case .turnTLS: "turnTls"
    }
}

/// A server from JavaScript; an unknown kind and a port that is none are refused.
func iceServerOf(kind: String, host: String, port: Int, user: String, password: String) throws(PhoneError) -> Phone.ICEServer {
    guard let known = Phone.ICEServer.Kind.allCases.first(where: { iceServerKindName($0) == kind }), let port = UInt16(exactly: port) else {
        throw .invalidArgument
    }
    return Phone.ICEServer(known, host: host, port: port, user: user, password: password)
}

/// The ICE of an account that names none, here and in the record that JavaScript fills.
let iceUnlessNamed = "off"

/// An account from JavaScript: an unknown transport is UDP. `caFile` is kept over every transport, as a TURN server over TLS needs
/// it too (as on Android). An unknown setting of encryption or ICE is refused: it must never become a plain call, or a direct
/// one, in silence.
func accountOf(
    user: String, password: String, domain: String, port: Int, transport: String, outboundProxy: String?, caFile: String?,
    mediaEncryption: String = "off", keyExchange: String = "sdes", ice: String = iceUnlessNamed, iceServers: [Phone.ICEServer] = [],
    followsNetworkChanges: Bool = false
) throws(PhoneError) -> Phone.Account {
    let mapped: Phone.Transport = switch transport {
    case "tls": .tls
    case "tcp": .tcp
    default: .udp
    }
    guard let encryption = Phone.MediaEncryption(rawValue: mediaEncryption), let keys = Phone.KeyExchange(rawValue: keyExchange),
        let ice = Phone.ICE(rawValue: ice)
    else {
        throw .invalidArgument
    }
    return Phone.Account(
        user: user, password: password, domain: domain, port: UInt16(clamping: port), transport: mapped,
        outboundProxy: outboundProxy, caFile: caFile, mediaEncryption: encryption, keyExchange: keys,
        ice: ice, iceServers: iceServers, followsNetworkChanges: followsNetworkChanges)
}

/// An account as `list` gives it to JavaScript.
func accountPayload(_ account: Phone.Account) -> [String: Any] {
    ["user": account.user, "password": account.password, "domain": account.domain, "port": Int(account.port),
     "transport": transportName(account.transport), "outboundProxy": account.outboundProxy as Any? ?? NSNull(),
     "caFile": account.caFile as Any? ?? NSNull(), "mediaEncryption": account.mediaEncryption.rawValue,
     "keyExchange": account.keyExchange.rawValue, "ice": account.ice.rawValue,
     "followsNetworkChanges": account.followsNetworkChanges,
     "iceServers": account.iceServers.map { server -> [String: Any] in
         ["kind": iceServerKindName(server.kind), "host": server.host, "port": Int(server.port), "user": server.user,
          "password": server.password]
     }]
}
