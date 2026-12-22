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

/// An account from JavaScript: an unknown transport is UDP; `caFile` counts for TLS only (as on Android). An unknown encryption
/// setting is refused: it must never become a plain call in silence.
func accountOf(
    user: String, password: String, domain: String, port: Int, transport: String, outboundProxy: String?, caFile: String?,
    mediaEncryption: String = "off", keyExchange: String = "sdes"
) throws(PhoneError) -> Phone.Account {
    let mapped: Phone.Transport = switch transport {
    case "tls": .tls
    case "tcp": .tcp
    default: .udp
    }
    guard let encryption = Phone.MediaEncryption(rawValue: mediaEncryption), let keys = Phone.KeyExchange(rawValue: keyExchange) else {
        throw .invalidArgument
    }
    return Phone.Account(
        user: user, password: password, domain: domain, port: UInt16(clamping: port), transport: mapped,
        outboundProxy: outboundProxy, caFile: mapped == .tls ? caFile : nil, mediaEncryption: encryption, keyExchange: keys)
}

/// An account as `list` gives it to JavaScript.
func accountPayload(_ account: Phone.Account) -> [String: Any] {
    ["user": account.user, "password": account.password, "domain": account.domain, "port": Int(account.port),
     "transport": transportName(account.transport), "outboundProxy": account.outboundProxy as Any? ?? NSNull(),
     "caFile": account.caFile as Any? ?? NSNull(), "mediaEncryption": account.mediaEncryption.rawValue,
     "keyExchange": account.keyExchange.rawValue]
}
