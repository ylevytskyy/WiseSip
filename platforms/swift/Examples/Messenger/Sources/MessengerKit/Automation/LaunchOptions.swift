import CryptoKit
import Foundation
import WiseSip

/// One step of `--script`: what a person would do, done by the app itself.
public enum ScriptStep: Equatable, Sendable {
    /// Seconds to let pass before the next step.
    case wait(Double)
    case text(peer: String, text: String)
    case call(peer: String, video: Bool)
    /// Answers the call that rings (waits for one, up to 30 s).
    case answer
    case hangUp
    case acceptKey(peer: String)
    case open(peer: String)
    case screen(Screen)
    /// Announces the screen as shot `<name>` (`MESSENGER shot <name> window=<n>`) and holds it until the gate has taken its
    /// picture and writes `<name>.ack` into `--shots-dir` (30 s at most, then an error line).
    case screenshot(name: String)
    case quit

    public enum Screen: String, Sendable { case chats, conversation, calls, contact }

    /// `wait=2`, `text=1212:Hi`, `call=1212`, `call-audio=1212`, `answer`, `hang-up`, `accept-key=1212`, `open=1212`,
    /// `screen=calls`, `screenshot=chat-list`, `quit`; nil for anything else. A text may hold colons but not a comma (the script is comma-separated).
    init?(_ step: String) {
        let parts = step.split(separator: "=", maxSplits: 1, omittingEmptySubsequences: false).map(String.init)
        let value = parts.count == 2 && !parts[1].isEmpty ? parts[1] : nil
        switch (parts[0], parts.count == 2, value) {
        case ("wait", _, let v?):
            guard let seconds = Double(v), seconds >= 0, seconds <= 3600 else { return nil }
            self = .wait(seconds)
        case ("text", _, let v?):
            let pair = v.split(separator: ":", maxSplits: 1, omittingEmptySubsequences: false).map(String.init)
            guard pair.count == 2, !pair[0].isEmpty, !pair[1].isEmpty else { return nil }
            self = .text(peer: pair[0], text: pair[1])
        case ("call", _, let v?): self = .call(peer: v, video: true)
        case ("call-audio", _, let v?): self = .call(peer: v, video: false)
        case ("accept-key", _, let v?): self = .acceptKey(peer: v)
        case ("open", _, let v?): self = .open(peer: v)
        case ("screen", _, let v?):
            guard let screen = Screen(rawValue: v) else { return nil }
            self = .screen(screen)
        case ("screenshot", _, let v?):
            guard v.count <= 40, v.allSatisfy({ $0.isASCII && ($0.isLowercase || $0.isNumber || $0 == "-") }) else { return nil }
            self = .screenshot(name: v)
        case ("answer", false, _): self = .answer
        case ("hang-up", false, _): self = .hangUp
        case ("quit", false, _): self = .quit
        default: return nil
        }
    }
}

/// Why the launch options were refused. Names an option or a position, never a value (an account's password).
public enum LaunchOptionsError: Error, Equatable, Sendable, CustomStringConvertible {
    case unknownOption(position: Int)
    case missingValue(option: String)
    case badValue(option: String)
    case badScriptStep(position: Int)

    public var description: String {
        switch self {
        case let .unknownOption(position): "unknown option at argument \(position)"
        case let .missingValue(option): "\(option) has no value"
        case let .badValue(option): "\(option) has a bad value"
        case let .badScriptStep(position): "--script step \(position) is not a step"
        }
    }
}

/// The options of an automated run (the live gate's, and the screenshots'). Honoured only in a Debug build: they carry a
/// password, so a Release build ignores them (`parse` returns nil), proven by the gate's `release` stage.
public struct LaunchOptions: Equatable, Sendable {
    /// `--account user:password@host:port`. Printing, debugging and dumping never show the password.
    public struct Account: Equatable, Sendable, CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
        public var user: String
        public var password: String
        public var host: String
        public var port: UInt16

        public init(user: String, password: String, host: String, port: UInt16) {
            self.user = user
            self.password = password
            self.host = host
            self.port = port
        }

        public var description: String { "\(user):<password>@\(host):\(port)" }
        public var debugDescription: String { description }
        public var customMirror: Mirror {
            Mirror(self, children: ["user": user, "host": host, "port": port], displayStyle: .struct)
        }

        /// The user is what precedes the first colon, the host and port what follows the last at sign.
        init?(_ text: String) {
            guard let colon = text.firstIndex(of: ":"), let at = text.lastIndex(of: "@"), colon < at else { return nil }
            let hostPort = text[text.index(after: at)...]
            guard let portColon = hostPort.lastIndex(of: ":"),
                  let port = UInt16(hostPort[hostPort.index(after: portColon)...]), port > 0 else { return nil }
            let user = String(text[..<colon])
            let host = String(hostPort[..<portColon])
            guard !user.isEmpty, !host.isEmpty, text.index(after: colon) < at else { return nil }
            self.init(user: user, password: String(text[text.index(after: colon)..<at]), host: host, port: port)
        }
    }

    public enum Transport: String, Sendable { case udp, tcp, tls }

    /// The store, state files, CA copy and Keychain service of this run.
    public var dataDir: String?
    public var account: Account?
    public var transport: Transport?
    public var caFile: String?
    /// `--media-encryption off|optional|required` and `--key-exchange sdes|dtls`: for every account of this run, not stored.
    public var mediaEncryption: Phone.MediaEncryption?
    public var keyExchange: Phone.KeyExchange?
    /// `--ice off|on|relayOnly` and `--turn user:password@host:port`, a TURN server over UDP: for every account of this run, not stored.
    public var ice: Phone.ICE?
    public var turn: Account?
    /// The TURN server as the SDK takes it.
    public var iceServers: [Phone.ICEServer] {
        turn.map { [Phone.ICEServer(.turnUDP, host: $0.host, port: $0.port, user: $0.user, password: $0.password)] } ?? []
    }
    /// `--follow-network`: every account of this run follows network changes; not stored.
    public var followNetwork = false
    public var synthetic = false
    /// `--seed`: fill an empty store with the sample chats and calls (`DemoSeed`).
    public var seed = false
    /// `--shots-dir <path>`: where the gate writes the `<name>.ack` files a `screenshot` step waits for.
    public var shotsDir: String?
    public var appearance: Appearance?
    /// `en` or `uk`.
    public var lang: String?
    public var script: [ScriptStep] = []

    public init() {}

    public var isEmpty: Bool { self == LaunchOptions() }

    /// `arguments` exclude the program name. nil in a Release build (the options are not honoured there). In a Debug build
    /// anything not understood throws: an unknown option or stray argument, a missing or bad value (a value never starts
    /// with `--`), an unknown script step. Nothing is half applied, and an error never carries a value (a password).
    public static func parse(_ arguments: [String]) throws -> LaunchOptions? {
        #if DEBUG
        var options = LaunchOptions()
        var i = 0
        func value(for option: String) throws -> String {
            guard i + 1 < arguments.count, !arguments[i + 1].hasPrefix("--"), !arguments[i + 1].isEmpty else {
                throw LaunchOptionsError.missingValue(option: option)
            }
            i += 1
            return arguments[i]
        }
        while i < arguments.count {
            let option = arguments[i]
            switch option {
            case "--data-dir": options.dataDir = try value(for: option)
            case "--account":
                guard let account = Account(try value(for: option)) else { throw LaunchOptionsError.badValue(option: option) }
                options.account = account
            case "--transport":
                guard let transport = Transport(rawValue: try value(for: option).lowercased()) else {
                    throw LaunchOptionsError.badValue(option: option)
                }
                options.transport = transport
            case "--ca-file": options.caFile = try value(for: option)
            case "--media-encryption":
                guard let encryption = Phone.MediaEncryption(rawValue: try value(for: option)) else {
                    throw LaunchOptionsError.badValue(option: option)
                }
                options.mediaEncryption = encryption
            case "--key-exchange":
                guard let keys = Phone.KeyExchange(rawValue: try value(for: option)) else {
                    throw LaunchOptionsError.badValue(option: option)
                }
                options.keyExchange = keys
            case "--ice":
                guard let ice = Phone.ICE(rawValue: try value(for: option)) else { throw LaunchOptionsError.badValue(option: option) }
                options.ice = ice
            case "--turn":
                guard let turn = Account(try value(for: option)) else { throw LaunchOptionsError.badValue(option: option) }
                options.turn = turn
            case "--follow-network": options.followNetwork = true
            case "--synthetic": options.synthetic = true
            case "--seed": options.seed = true
            case "--shots-dir": options.shotsDir = try value(for: option)
            case "--appearance":
                guard let appearance = Appearance(rawValue: try value(for: option)) else { throw LaunchOptionsError.badValue(option: option) }
                options.appearance = appearance
            case "--lang":
                let lang = try value(for: option)
                guard ["en", "uk"].contains(lang) else { throw LaunchOptionsError.badValue(option: option) }
                options.lang = lang
            case "--script":
                var steps: [ScriptStep] = []
                for (position, text) in try value(for: option).split(separator: ",", omittingEmptySubsequences: false).enumerated() {
                    guard let step = ScriptStep(String(text)) else { throw LaunchOptionsError.badScriptStep(position: position) }
                    steps.append(step)
                }
                options.script = steps
            default:
                // "-Key value" is the system's argument domain (Xcode passes -NSDocumentRevisionsDebugMode YES): skip the pair.
                guard option.hasPrefix("-"), !option.hasPrefix("--"), option.count > 1 else {
                    throw LaunchOptionsError.unknownOption(position: i)
                }
                guard i + 1 < arguments.count else { throw LaunchOptionsError.missingValue(option: option) }
                i += 1
            }
            i += 1
        }
        return options
        #else
        return nil
        #endif
    }

    /// The Keychain service of this run: the app's plus the data directory's name, so runs never share keys or trust.
    public func keychainService(base: String) -> String {
        guard let dataDir else { return base }
        let name = URL(fileURLWithPath: dataDir).lastPathComponent
        return name.isEmpty || name == "/" ? base : "\(base).\(name)"
    }
}

/// The lines the app prints in an automated run. A text is shown as its length and a hash, never as itself.
public enum AutomationLine {
    /// `len=<UTF-8 bytes> sha=<first 12 hex digits of the SHA-256>`.
    public static func fingerprint(_ text: String) -> String {
        let digest = SHA256.hash(data: Data(text.utf8)).map { String(format: "%02x", $0) }.joined()
        return "len=\(text.utf8.count) sha=\(digest.prefix(12))"
    }

    /// The runner has begun, before any account work: the gate times the launch and the registration apart.
    public static func started(user: String?) -> String { "MESSENGER started" + (user.map { " \($0)" } ?? "") }
    public static func registered(user: String) -> String { "MESSENGER registered \(user)" }
    public static func sent(id: UInt64, text: String) -> String { "MESSENGER sent \(id) \(fingerprint(text))" }
    public static func sendFailed(reason: String) -> String { "MESSENGER send-failed \(oneLine(reason))" }
    public static func delivered(id: UInt64) -> String { "MESSENGER delivered \(id)" }
    public static func received(from: String, encrypted: Bool, text: String) -> String {
        "MESSENGER received from=\(from) encrypted=\(encrypted ? 1 : 0) \(fingerprint(text))"
    }
    public static func keyChanged(peer: String) -> String { "MESSENGER key-changed \(peer)" }
    public static func banner(peer: String, count: Int) -> String { "MESSENGER banner \(peer) count=\(count)" }
    public static func call(phase: String, video: Bool) -> String { "MESSENGER call \(phase) video=\(video ? 1 : 0)" }
    /// A screen the app shows that the gate waits for (`incoming-call`: the SDK's IncomingCallView).
    public static func screen(_ name: String) -> String { "MESSENGER screen \(name)" }
    public static func videoDecoded(_ count: UInt64) -> String { "MESSENGER video decoded=\(count)" }

    private static func oneLine(_ text: String) -> String {
        String(text.map { $0 == "\n" || $0 == "\r" ? " " : $0 })
    }
}
