import Foundation

/// How the call screens name the far end: the app's name for the person, else the user part of the address the PBX sent.
enum RemoteName {
    static func text(name: String?, remote: String) -> String {
        let name = name?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !name.isEmpty { return name }
        // The far end chooses the address: what cannot be seen in it is left out.
        let address = trimmed(remote.unicodeScalars.filter(isPrintable)[...])
        let short = user(of: address)
        if !short.isEmpty { return short }
        // Nothing to see at all: its escapes, as a call screen without a title says less.
        return address.isEmpty ? remote.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? "" : text(address)
    }

    private typealias Scalars = String.UnicodeScalarView.SubSequence

    /// `1213` from `sip:1213@host`, `"Front desk" <sip:1213@host>`, `1213@host`, `tel:1213;ext=1` and `1213`; the host when
    /// the address has no user. Read by scalars: a combining mark would join a quote or a bracket and hide it.
    private static func user(of remote: Scalars) -> String {
        var address = remote
        // A quoted display name may hold anything, also a "<".
        if address.first == "\"" {
            var escaped = false
            let end = address.dropFirst().firstIndex {
                if escaped { escaped = false; return false }
                escaped = $0 == "\\"
                return $0 == "\""
            }
            if let end { address = address[address.index(after: end)...] }
        }
        if let open = address.firstIndex(of: "<") { address = address[address.index(after: open)...].prefix { $0 != ">" } }
        for scheme in ["sips:", "sip:", "tel:"] where text(address.prefix(scheme.count)).lowercased() == scheme {
            address = address.dropFirst(scheme.count)
            break
        }
        if let at = address.firstIndex(of: "@") {
            // Parameters and a password may follow the user; neither is the person's name.
            let user = trimmed(address[..<at].prefix { $0 != ";" && $0 != ":" })
            if !user.isEmpty { return unescaped(text(user)) }
            address = address[address.index(after: at)...]
        }
        address = address.prefix { $0 != ";" && $0 != "?" }
        // An IPv6 host keeps its brackets: its colons are not a port's.
        if address.first == "[", let close = address.lastIndex(of: "]") { return text(address[...close]) }
        return unescaped(text(trimmed(address.prefix { $0 != ":" })))
    }

    private static func text(_ scalars: Scalars) -> String { String(String.UnicodeScalarView(scalars)) }

    private static func trimmed(_ scalars: Scalars) -> Scalars {
        guard let first = scalars.firstIndex(where: { !$0.properties.isWhitespace }),
              let last = scalars.lastIndex(where: { !$0.properties.isWhitespace }) else { return scalars.prefix(0) }
        return scalars[first...last]
    }

    /// Takes `%20` and the like for what they stand for, unless that is no text a person can see: the far end chooses them,
    /// and a line break or a text-direction override could dress it up as someone else.
    private static func unescaped(_ user: String) -> String {
        guard let plain = user.removingPercentEncoding, plain.unicodeScalars.allSatisfy(isPrintable) else { return user }
        let seen = trimmed(plain.unicodeScalars[...])
        return seen.isEmpty ? user : text(seen)
    }

    private static func isPrintable(_ scalar: Unicode.Scalar) -> Bool {
        // A filler letter and the empty braille cell are letters and symbols by category, and blank on the screen.
        if scalar.properties.isDefaultIgnorableCodePoint || scalar == "\u{2800}" { return false }
        return switch scalar.properties.generalCategory {
        case .control, .format, .lineSeparator, .paragraphSeparator, .surrogate, .privateUse, .unassigned: false
        default: true
        }
    }
}
