import Foundation

/// One step of `--script`: what a person would do, done by the app itself at its time.
public enum ScriptStep: Equatable, Sendable {
    /// Seconds to let pass before the next step.
    case wait(Double)
    case call(String, video: Bool)
    case answer(video: Bool)
    case decline
    case hold
    case resume
    case mute(Bool)
    case camera(Bool)
    case digits(String)
    case hangUp
    /// `call-from=1171:1173`, `call-audio-from=1171:1173`: the account `user` dials `target`.
    case callFrom(user: String, target: String, video: Bool)
    /// `answer=<user>`: the account `user` answers its ringing call.
    case answerAccount(String)
    case holdAccount(String)
    case resumeAccount(String)
    case hangUpAccount(String)
    case merge
    case split(String)
    /// Waits up to 30 s until this many accounts have a call (1...8).
    case waitCalls(Int)
    case screenshot

    /// `wait=2`, `call=1003`, `call-audio=1003`, `answer`, `answer-audio`, `decline`, `hold`, `resume`,
    /// `mute`, `unmute`, `camera-off`, `camera-on`, `digits=12#`, `hang-up`; per account: `call-from=1171:1173`,
    /// `call-audio-from=`, `answer=<user>`, `hold=<user>`, `resume=<user>`, `hang-up=<user>`, `split=<user>`;
    /// `merge`, `wait-calls=2`, `screenshot`; nil for anything else.
    public init?(_ text: String) {
        let parts = text.split(separator: "=", maxSplits: 1).map(String.init)
        let value = parts.count == 2 && !parts[1].isEmpty ? parts[1] : nil
        switch (parts.first ?? "", value) {
        case ("wait", let v?):
            guard let seconds = Double(v), seconds >= 0, seconds <= 3600 else { return nil }
            self = .wait(seconds)
        case ("call-from", let v?), ("call-audio-from", let v?):
            let pair = v.split(separator: ":", maxSplits: 1, omittingEmptySubsequences: false).map(String.init)
            guard pair.count == 2, !pair[0].isEmpty, !pair[1].isEmpty else { return nil }
            self = .callFrom(user: pair[0], target: pair[1], video: parts[0] == "call-from")
        case ("answer", let v?): self = .answerAccount(v)
        case ("hold", let v?): self = .holdAccount(v)
        case ("resume", let v?): self = .resumeAccount(v)
        case ("hang-up", let v?): self = .hangUpAccount(v)
        case ("split", let v?): self = .split(v)
        case ("merge", nil): self = .merge
        case ("screenshot", nil): self = .screenshot
        case ("wait-calls", let v?):
            guard let n = Int(v), (1...8).contains(n) else { return nil }
            self = .waitCalls(n)
        case ("call", let v?): self = .call(v, video: true)
        case ("call-audio", let v?): self = .call(v, video: false)
        case ("digits", let v?): self = .digits(v)
        case ("answer", nil): self = .answer(video: true)
        case ("answer-audio", nil): self = .answer(video: false)
        case ("decline", nil): self = .decline
        case ("hold", nil): self = .hold
        case ("resume", nil): self = .resume
        case ("mute", nil): self = .mute(true)
        case ("unmute", nil): self = .mute(false)
        case ("camera-off", nil): self = .camera(false)
        case ("camera-on", nil): self = .camera(true)
        case ("hang-up", nil): self = .hangUp
        default: return nil
        }
    }
}

/// An account given on the command line.
public struct LaunchAccount: Equatable, Sendable {
    public var user: String
    public var password: String

    public init(user: String, password: String) {
        self.user = user
        self.password = password
    }
}

/// The launch arguments of the demo app. Unknown or malformed arguments are ignored.
public struct LaunchOptions: Equatable, Sendable {
    public var user: String?
    public var password: String?
    public var server: String?
    public var port: UInt16?
    /// nil: not given; false: UDP; true: TCP.
    public var tcp: Bool?
    public var synthetic = false
    public var silent = false
    public var autoRegister = false
    public var autoAnswer = false
    public var autoCall: String?
    /// Steps the app takes by itself after it started, comma-separated in `--script`.
    public var script: [ScriptStep] = []
    public var logFile: String?
    public var snapshotFile: String?
    public var windowX: Double?
    public var windowY: Double?
    /// `--account user:password`, repeatable; server, port and transport come from the shared flags.
    public var extraAccounts: [LaunchAccount] = []
    public var windowPNG: String?

    /// Any of the five account flags, or an extra account: the accounts live in an ephemeral store.
    public var isEphemeral: Bool {
        user != nil || password != nil || server != nil || port != nil || tcp != nil || !extraAccounts.isEmpty
    }

    /// `--user`/`--password` first (when a user is given), then the extra accounts.
    public var cliAccounts: [LaunchAccount] {
        var all: [LaunchAccount] = []
        if let user, !user.isEmpty { all.append(LaunchAccount(user: user, password: password ?? "")) }
        return all + extraAccounts
    }

    public init() {}

    /// `args` excludes the program name.
    public static func parse(_ args: [String]) -> LaunchOptions {
        var o = LaunchOptions()
        var i = 0
        func value() -> String? {
            guard i + 1 < args.count else { return nil }
            i += 1
            return args[i]
        }
        while i < args.count {
            switch args[i] {
            case "--user": o.user = value()
            case "--password": o.password = value()
            case "--server": o.server = value()
            case "--port": o.port = value().flatMap { UInt16($0) }
            case "--transport":
                switch value()?.lowercased() {
                case "udp": o.tcp = false
                case "tcp": o.tcp = true
                default: break
                }
            case "--synthetic": o.synthetic = true
            case "--silent": o.silent = true
            case "--auto-register": o.autoRegister = true
            case "--auto-answer": o.autoAnswer = true
            case "--auto-call": o.autoCall = value()
            case "--script": o.script = (value() ?? "").split(separator: ",").compactMap { ScriptStep(String($0)) }
            case "--account":
                if let v = value() {
                    let pair = v.split(separator: ":", maxSplits: 1, omittingEmptySubsequences: false).map(String.init)
                    if pair.count == 2, !pair[0].isEmpty, !pair[1].isEmpty {
                        o.extraAccounts.append(LaunchAccount(user: pair[0], password: pair[1]))
                    }
                }
            case "--window-png": o.windowPNG = value()
            case "--log": o.logFile = value()
            case "--snapshot": o.snapshotFile = value()
            case "--window-x": o.windowX = value().flatMap { Double($0) }
            case "--window-y": o.windowY = value().flatMap { Double($0) }
            default: break
            }
            i += 1
        }
        return o
    }
}
