import Foundation

/// The far end of a call as the UI names it, read from a dialled number or a SIP From value.
public struct Peer: Equatable, Sendable {
    /// The display name, else the user part, else the host.
    public let name: String
    /// `user@host`, without scheme, port or parameters; a bare number stays as it is.
    public let address: String

    public init(_ raw: String) {
        let text = raw.trimmingCharacters(in: .whitespaces)
        var display = ""
        var uri = text
        if let open = text.firstIndex(of: "<") {
            display = text[..<open].trimmingCharacters(in: .whitespaces)
                .trimmingCharacters(in: CharacterSet(charactersIn: "\""))
            let rest = text[text.index(after: open)...]
            uri = String(rest[..<(rest.firstIndex(of: ">") ?? rest.endIndex)])
        }
        for scheme in ["sips:", "sip:", "tel:"] where uri.lowercased().hasPrefix(scheme) {
            uri.removeFirst(scheme.count)
            break
        }
        if let cut = uri.firstIndex(where: { $0 == ";" || $0 == "?" }) { uri = String(uri[..<cut]) }
        var user = ""
        var host = uri
        if let at = uri.lastIndex(of: "@") {
            user = String(uri[..<at])
            host = String(uri[uri.index(after: at)...])
        }
        // A port, but not the colons of an IPv6 literal.
        if host.hasPrefix("["), let close = host.firstIndex(of: "]") {
            host = String(host[...close])
        } else if let colon = host.lastIndex(of: ":"), host.firstIndex(of: ":") == colon {
            host = String(host[..<colon])
        }
        if user.isEmpty {
            address = host
        } else {
            address = "\(user)@\(host)"
        }
        if !display.isEmpty {
            name = display
        } else if !user.isEmpty {
            name = user
        } else if !host.isEmpty {
            name = host
        } else {
            name = "Unknown"
        }
    }

    /// Up to two letters for an avatar; empty when the name has no letters (a number).
    public var initials: String {
        let words = name.split(whereSeparator: { !$0.isLetter && !$0.isNumber })
        let letters = words.compactMap { $0.first }.filter(\.isLetter).prefix(2)
        return String(letters).uppercased()
    }

    /// A colour for the avatar, the same on every run: 0 ..< 1.
    /// It follows the user part, so a dialled "1003" and a caller "sip:1003@host" share it.
    public var hue: Double {
        let user = address.split(separator: "@").first.map(String.init) ?? address
        var hash: UInt64 = 0xcbf2_9ce4_8422_2325
        for byte in user.utf8 { hash = (hash ^ UInt64(byte)) &* 0x0000_0100_0000_01b3 }
        // The top bits of the product mix every byte; the low ones barely differ for "1001" and "1003".
        hash = (hash ^ (hash >> 29)) &* 0x9e37_79b9_7f4a_7c15
        return Double(hash >> 40) / Double(1 << 24)
    }
}

public enum CallClock {
    /// `m:ss`, or `h:mm:ss` from one hour on.
    public static func format(_ seconds: Double) -> String {
        let total = Int(max(0, seconds))
        let h = total / 3600, m = (total % 3600) / 60, s = total % 60
        let ss = s < 10 ? "0\(s)" : "\(s)"
        if h == 0 { return "\(m):\(ss)" }
        return "\(h):\(m < 10 ? "0\(m)" : "\(m)"):\(ss)"
    }
}
