import AVFoundation
import Foundation
import Testing
import WiseSip

// The conformance runner of the Swift SDK. The format is in conformance/README.md; the reference runner is
// crates/wisesip-abi/tests/conformance.rs. This file uses the public API of Phone and Call only.

// MARK: - The model

enum Json {
    case null, bool(Bool), number(Double), string(String), array([Json]), object([(key: String, value: Json)])
}

struct ScenarioError: Error { var message: String }

/// A small JSON reader that keeps the order of an object's keys and its repeated keys (the format refuses
/// an end object that names a server kind twice, which `JSONSerialization` would not show).
struct JsonReader {
    private let text: [UInt8]
    private var at = 0

    static func parse(_ text: String) throws(ScenarioError) -> Json {
        var reader = JsonReader(text: Array(text.utf8))
        let value = try reader.value()
        reader.blank()
        if reader.at != reader.text.count { throw reader.fail("text after the value") }
        return value
    }

    private init(text: [UInt8]) { self.text = text }

    private func fail(_ what: String) -> ScenarioError { ScenarioError(message: "bad JSON at byte \(at): \(what)") }

    private mutating func blank() {
        while at < text.count, [0x20, 0x09, 0x0A, 0x0D].contains(text[at]) { at += 1 }
    }

    private mutating func word(_ word: String, _ value: Json) throws(ScenarioError) -> Json {
        let bytes = Array(word.utf8)
        guard text.count - at >= bytes.count, Array(text[at..<at + bytes.count]) == bytes else {
            throw fail("unknown word")
        }
        at += bytes.count
        return value
    }

    private mutating func value() throws(ScenarioError) -> Json {
        blank()
        guard at < text.count else { throw fail("the text ends") }
        switch text[at] {
        case UInt8(ascii: "{"):
            at += 1
            var fields: [(key: String, value: Json)] = []
            while true {
                blank()
                if at < text.count, text[at] == UInt8(ascii: "}"), fields.isEmpty {
                    at += 1
                    break
                }
                guard at < text.count, text[at] == UInt8(ascii: "\"") else { throw fail("a key was expected") }
                let key = try string()
                blank()
                guard at < text.count, text[at] == UInt8(ascii: ":") else { throw fail("':' was expected") }
                at += 1
                fields.append((key, try value()))
                blank()
                guard at < text.count else { throw fail("',' or '}' was expected") }
                at += 1
                if text[at - 1] == UInt8(ascii: "}") { break }
                if text[at - 1] != UInt8(ascii: ",") { at -= 1; throw fail("',' or '}' was expected") }
            }
            return .object(fields)
        case UInt8(ascii: "["):
            at += 1
            var items: [Json] = []
            while true {
                blank()
                if items.isEmpty, at < text.count, text[at] == UInt8(ascii: "]") {
                    at += 1
                    break
                }
                items.append(try value())
                blank()
                guard at < text.count else { throw fail("',' or ']' was expected") }
                at += 1
                if text[at - 1] == UInt8(ascii: "]") { break }
                if text[at - 1] != UInt8(ascii: ",") { at -= 1; throw fail("',' or ']' was expected") }
            }
            return .array(items)
        case UInt8(ascii: "\""): return .string(try string())
        case UInt8(ascii: "t"): return try word("true", .bool(true))
        case UInt8(ascii: "f"): return try word("false", .bool(false))
        case UInt8(ascii: "n"): return try word("null", .null)
        default:
            let start = at
            while at < text.count, "-+.eE0123456789".utf8.contains(text[at]) { at += 1 }
            guard let number = Double(String(decoding: text[start..<at], as: UTF8.self)) else {
                throw fail("a value was expected")
            }
            return .number(number)
        }
    }

    private mutating func string() throws(ScenarioError) -> String {
        at += 1  // the opening quote
        var out: [UInt8] = []
        while true {
            guard at < text.count else { throw fail("a string is not closed") }
            let byte = text[at]
            at += 1
            if byte == UInt8(ascii: "\"") { break }
            guard byte == UInt8(ascii: "\\") else {
                out.append(byte)
                continue
            }
            guard at < text.count else { throw fail("a string is not closed") }
            let escape = text[at]
            at += 1
            switch escape {
            case UInt8(ascii: "\""), UInt8(ascii: "\\"), UInt8(ascii: "/"): out.append(escape)
            case UInt8(ascii: "n"): out.append(10)
            case UInt8(ascii: "t"): out.append(9)
            case UInt8(ascii: "r"): out.append(13)
            case UInt8(ascii: "b"): out.append(8)
            case UInt8(ascii: "f"): out.append(12)
            case UInt8(ascii: "u"):
                guard at + 4 <= text.count,
                    let code = UInt32(String(decoding: text[at..<at + 4], as: UTF8.self), radix: 16),
                    let scalar = Unicode.Scalar(code)
                else { throw fail("a \\u escape is not a character") }
                at += 4
                out.append(contentsOf: Array(String(Character(scalar)).utf8))
            default: throw fail("an unknown escape")
            }
        }
        guard let string = String(bytes: out, encoding: .utf8) else {
            throw fail("a string is not UTF-8")
        }
        return string
    }
}

/// The tone judgement of conformance/README.md (the same numbers as TONE_PRESENT and TONE_ABSENT of
/// crates/wisesip-audio/src/tone.rs).
enum Goertzel {
    static let present = 4.0e6
    static let absent = 4.0e5

    /// The Goertzel power of `samples` at `hz`, divided by the square of the sample count.
    static func power(_ samples: [Int16], hz: Int, rate: Int) -> Double {
        guard !samples.isEmpty, rate > 0 else { return 0 }
        let coefficient = 2 * cos(2 * Double.pi * Double(hz) / Double(rate))
        var (previous, before) = (0.0, 0.0)
        for sample in samples {
            let current = Double(sample) + coefficient * previous - before
            before = previous
            previous = current
        }
        let n = Double(samples.count)
        return (previous * previous + before * before - coefficient * previous * before) / (n * n)
    }
}

enum Target: Equatable { case phone(Int), literal(String) }

enum Action: Equatable {
    case start(refused: Bool, toneHz: UInt32?, e2e: Bool)
    /// A plain text, or an end-to-end one; `to` is the phone that is the peer.
    case sendText(to: Int, text: String, encrypted: Bool)
    case dial(Target, video: Bool)
    case answer(video: Bool)
    case decline, hangUp, hold, resume
    case dtmf(String)
    case mute(Bool), camera(Bool)
    case stop
    case wait(milliseconds: Int)
    /// The Bridge's `ws_bridge_merge`, `ws_bridge_split`, `ws_bridge_focus`, `ws_bridge_hold`.
    case merge([Int])
    case split, focus, bridgeHold
}

/// What an `expect call` accepts as the end: one list for every server, or one list per server kind.
enum EndSpec {
    case any([CallEnd.Kind])
    case perKind([(kind: String, ends: [CallEnd.Kind])])

    /// The list the server of `kind` takes; nil when a per-kind object has none for it.
    func list(for kind: String) -> [CallEnd.Kind]? {
        switch self {
        case .any(let list): list
        case .perKind(let lists): lists.first { $0.kind == kind }?.ends
        }
    }

    /// An object holds the list of the run's kind and no other.
    func accepts(_ end: CallEnd.Kind, kind: String) -> Bool { list(for: kind)?.contains(end) ?? false }
}

enum Expectation {
    case registration(String)
    case call(state: String, video: Bool?, held: Bool?, remoteHeld: Bool?, ends: EndSpec?)
    case media(audioFramesMin: Int, picturesMin: Int)
    case tone(hz: Int, present: Bool, windowMilliseconds: Int)
    case leg(String)
    /// The phone has received, since it started, a text from the phone `from` with exactly that text.
    case text(from: Int, text: String, encrypted: Bool)
    /// The far end has decrypted the newest text the phone sent (end-to-end only).
    case delivered
}

enum Step {
    case perform(phone: Int, action: Action, error: PhoneError?)
    case expect(phone: Int, what: Expectation, withinMilliseconds: Int)
    /// Starts the scenario's one Bridge; the phones it names are started on it.
    case bridge(phones: [Int], toneHz: UInt32?, error: PhoneError?)

    /// The phones the step names (the Bridge's speaker is not one).
    var phones: [Int] {
        switch self {
        case .bridge(let phones, _, _): phones
        case .expect(let phone, .text(let from, _, _), _): [phone, from]
        case .expect(let phone, _, _): phone == Scenario.bridgeSlot ? [] : [phone]
        case .perform(let phone, let action, _):
            switch action {
            case .dial(.phone(let other), _): [phone, other]
            case .merge(let phones): phones
            case .sendText(let to, _, _): [phone, to]
            default: [phone]
            }
        }
    }
}

struct Scenario {
    var name: String
    var servers: [String]
    var steps: [Step]

    /// A scenario, or why it cannot be played (with the number of the step that is wrong).
    static func parse(_ text: String) throws(ScenarioError) -> Scenario {
        var fields = try Fields(try JsonReader.parse(text))
        guard let name = try fields.string("name") else { throw ScenarioError(message: "field \"name\" is missing") }
        guard case .array(let serverItems)? = fields.take("servers") else {
            throw ScenarioError(message: "field \"servers\" is not a list")
        }
        var servers: [String] = []
        for item in serverItems {
            guard case .string(let server) = item else { throw ScenarioError(message: "a server is not a string") }
            servers.append(server)
        }
        guard case .array(let stepItems)? = fields.take("steps") else {
            throw ScenarioError(message: "field \"steps\" is not a list")
        }
        try fields.finish()
        var steps: [Step] = []
        for (index, item) in stepItems.enumerated() {
            do { steps.append(try parseStep(item)) } catch { throw ScenarioError(message: "step \(index + 1): \(error.message)") }
        }
        // An end per server kind holds a list for every kind the scenario plays on.
        // One Bridge, before the start of every phone it names.
        var started: Set<Int> = []
        var bridged = false
        for (index, step) in steps.enumerated() {
            switch step {
            case .bridge(let phones, _, _):
                if bridged { throw ScenarioError(message: "step \(index + 1): a second bridge step") }
                bridged = true
                if let late = phones.first(where: started.contains) {
                    throw ScenarioError(
                        message: "step \(index + 1): bridge comes after the start of phone \(phoneName(late))")
                }
            case .perform(let phone, .start, _): started.insert(phone)
            default: break
            }
        }
        for (index, step) in steps.enumerated() {
            guard case .expect(_, .call(_, _, _, _, .perKind(let lists)?), _) = step else { continue }
            if let kind = servers.first(where: { kind in !lists.contains { $0.kind == kind } }) {
                throw ScenarioError(message: "step \(index + 1): end has no list for server \(kind)")
            }
        }
        return Scenario(name: name, servers: servers, steps: steps)
    }

    /// The end of every `expect call` that has one.
    var endSpecs: [EndSpec] {
        steps.compactMap { step in
            if case .expect(_, .call(_, _, _, _, let ends?), _) = step { ends } else { nil }
        }
    }
}

// MARK: - Reading the steps

/// The names of `specs/platform-sdks/spec.md`, The call model, Names.
enum Names {
    static let registrationStates = ["registering", "registered", "failed", "lost", "stopped"]
    static let callStates = ["calling", "ringing", "incoming", "active", "ended"]
    static let serverKinds = ["testproxy", "pbx"]
    static let legModes = ["idle", "held", "private", "merged"]
    static let ends: [(String, CallEnd.Kind)] = [
        ("local_hangup", .localHangup), ("remote_hangup", .remoteHangup), ("declined", .declined), ("busy", .busy),
        ("not_found", .notFound), ("rejected", .rejected), ("no_answer", .noAnswer), ("cancelled", .cancelled),
        ("missed", .missed), ("local_declined", .localDeclined), ("network", .network), ("media", .media),
        ("invalid_target", .invalidTarget), ("media_timeout", .mediaTimeout),
        ("session_expired", .sessionExpired), ("no_ack", .noAck), ("registration_lost", .registrationLost),
        ("phone_stopped", .phoneStopped),
    ]
    /// `abiMismatch` is not a command error of the call model.
    static let errors: [(String, PhoneError)] = [
        ("invalid_argument", .invalidArgument), ("stopped", .stopped), ("not_registered", .notRegistered),
        ("busy", .busy), ("no_such_call", .noSuchCall), ("wrong_state", .wrongState),
        ("unsupported", .unsupported), ("in_callback", .inCallback), ("merged", .merged), ("not_merged", .notMerged),
    ]

    static func name(of error: PhoneError) -> String { errors.first { $0.1 == error }?.0 ?? "\(error)" }

    static func name(of kind: CallEnd.Kind) -> String {
        ends.first { $0.1 == kind }?.0 ?? "\(kind)"
    }
}

/// The fields of one object; whatever is not taken is an unknown field.
struct Fields {
    private var fields: [(key: String, value: Json)]

    init(_ json: Json) throws(ScenarioError) {
        guard case .object(let fields) = json else { throw ScenarioError(message: "not an object") }
        self.fields = fields
    }

    mutating func take(_ name: String) -> Json? {
        guard let at = fields.firstIndex(where: { $0.key == name }) else { return nil }
        return fields.remove(at: at).value
    }

    mutating func string(_ name: String) throws(ScenarioError) -> String? {
        switch take(name) {
        case nil: return nil
        case .string(let value)?: return value
        default: throw ScenarioError(message: "field \"\(name)\" is not a string")
        }
    }

    mutating func bool(_ name: String) throws(ScenarioError) -> Bool? {
        switch take(name) {
        case nil: return nil
        case .bool(let value)?: return value
        default: throw ScenarioError(message: "field \"\(name)\" is not true or false")
        }
    }

    mutating func count(_ name: String) throws(ScenarioError) -> Int? {
        switch take(name) {
        case nil: return nil
        case .number(let value)? where value >= 0 && value.rounded(.towardZero) == value && value < 1e9: return Int(value)
        default: throw ScenarioError(message: "field \"\(name)\" is not a whole number")
        }
    }

    func required<T>(_ name: String, _ value: T?) throws(ScenarioError) -> T {
        guard let value else { throw ScenarioError(message: "field \"\(name)\" is missing") }
        return value
    }

    func finish() throws(ScenarioError) {
        if let first = fields.first { throw ScenarioError(message: "unknown field \"\(first.key)\"") }
    }
}

extension Scenario {
    private static func phone(_ fields: inout Fields) throws(ScenarioError) -> Int {
        try index(of: try fields.required("phone", try fields.string("phone")))
    }

    /// The slot of the Bridge's speaker, for `expect tone`.
    static let bridgeSlot = 4

    private static func index(of name: String) throws(ScenarioError) -> Int {
        guard let index = ["a", "b", "c", "d"].firstIndex(of: name) else {
            throw ScenarioError(message: "unknown phone \"\(name)\"")
        }
        return index
    }

    private static func phoneList(_ fields: inout Fields) throws(ScenarioError) -> [Int] {
        guard case .array(let items) = try fields.required("phones", fields.take("phones")) else {
            throw ScenarioError(message: "field \"phones\" is not a list of phones")
        }
        var phones: [Int] = []
        for item in items {
            guard case .string(let name) = item else { throw ScenarioError(message: "a phone is not a string") }
            phones.append(try index(of: name))
        }
        return phones
    }

    /// `tone_hz`: the tone of an audio input or of the Bridge's microphone, 1 to 3999.
    private static func toneHz(_ fields: inout Fields) throws(ScenarioError) -> UInt32? {
        guard let hz = try fields.count("tone_hz") else { return nil }
        guard (1...3999).contains(hz) else { throw ScenarioError(message: "field \"tone_hz\" is \(hz), not from 1 to 3999") }
        return UInt32(hz)
    }

    private static func endList(_ items: [Json]) throws(ScenarioError) -> [CallEnd.Kind] {
        var list: [CallEnd.Kind] = []
        for item in items {
            guard case .string(let name) = item else { throw ScenarioError(message: "an end is not a string") }
            guard let kind = Names.ends.first(where: { $0.0 == name })?.1 else {
                throw ScenarioError(message: "unknown end \"\(name)\"")
            }
            list.append(kind)
        }
        return list
    }

    private static func endSpec(_ json: Json) throws(ScenarioError) -> EndSpec {
        switch json {
        case .array(let items): return .any(try endList(items))
        case .object(let kinds):
            var lists: [(kind: String, ends: [CallEnd.Kind])] = []
            for (kind, value) in kinds {
                guard Names.serverKinds.contains(kind) else {
                    throw ScenarioError(message: "end names \"\(kind)\", which is not a server kind")
                }
                if lists.contains(where: { $0.kind == kind }) {
                    throw ScenarioError(message: "end names server \(kind) twice")
                }
                guard case .array(let items) = value else {
                    throw ScenarioError(message: "end of server \(kind) is not a list")
                }
                do { lists.append((kind, try endList(items))) } catch {
                    throw ScenarioError(message: "end of server \(kind): \(error.message)")
                }
            }
            return .perKind(lists)
        default: throw ScenarioError(message: "field \"end\" is not a list of ends or an object")
        }
    }

    fileprivate static func parseStep(_ json: Json) throws(ScenarioError) -> Step {
        var fields = try Fields(json)
        let (action, expect) = (try fields.string("do"), try fields.string("expect"))
        switch (action, expect) {
        case (let action?, nil):
            // A wait cannot be refused, so it has no "error": there the field is an unknown one.
            var error: PhoneError?
            if action != "wait", let name = try fields.string("error") {
                guard let known = Names.errors.first(where: { $0.0 == name })?.1 else {
                    throw ScenarioError(message: "unknown command error \"\(name)\"")
                }
                error = known
            }
            var phone = 0
            let parsed: Action
            switch action {
            case "start":
                phone = try Self.phone(&fields)
                let tone = try toneHz(&fields)
                let e2e = try fields.bool("e2e") ?? false
                switch try fields.string("account") {
                case nil: parsed = .start(refused: false, toneHz: tone, e2e: e2e)
                case "refused"?: parsed = .start(refused: true, toneHz: tone, e2e: e2e)
                case let other?: throw ScenarioError(message: "unknown account \"\(other)\"")
                }
            case "send_text":
                phone = try Self.phone(&fields)
                let (to, text) = (try fields.string("to"), try fields.string("text"))
                parsed = .sendText(
                    to: try index(of: try fields.required("to", to)), text: try fields.required("text", text),
                    encrypted: try fields.bool("encrypted") ?? false)
            case "bridge":
                let phones = try phoneList(&fields)
                let tone = try toneHz(&fields)
                try fields.finish()
                return .bridge(phones: phones, toneHz: tone, error: error)
            case "merge":
                let phones = try phoneList(&fields)
                phone = phones.first ?? 0
                parsed = .merge(phones)
            case "split", "focus", "bridge_hold":
                phone = try Self.phone(&fields)
                parsed = action == "split" ? .split : action == "focus" ? .focus : .bridgeHold
            case "dial":
                phone = try Self.phone(&fields)
                let (to, target) = (try fields.string("to"), try fields.string("target"))
                switch (to, target) {
                case (let to?, nil): parsed = .dial(.phone(try index(of: to)), video: try fields.bool("video") ?? false)
                case (nil, let target?): parsed = .dial(.literal(target), video: try fields.bool("video") ?? false)
                default: throw ScenarioError(message: "dial takes one of \"to\" and \"target\"")
                }
            case "answer":
                phone = try Self.phone(&fields)
                parsed = .answer(video: try fields.bool("video") ?? false)
            case "decline", "hang_up", "hold", "resume", "stop":
                phone = try Self.phone(&fields)
                parsed =
                    switch action {
                    case "decline": .decline
                    case "hang_up": .hangUp
                    case "hold": .hold
                    case "resume": .resume
                    default: .stop
                    }
            case "dtmf":
                phone = try Self.phone(&fields)
                parsed = .dtmf(try fields.required("digits", try fields.string("digits")))
            case "mute", "camera":
                phone = try Self.phone(&fields)
                let on = try fields.required("on", try fields.bool("on"))
                parsed = action == "mute" ? .mute(on) : .camera(on)
            case "wait":
                parsed = .wait(milliseconds: try fields.required("ms", try fields.count("ms")))
            default: throw ScenarioError(message: "unknown do \"\(action)\"")
            }
            try fields.finish()
            return .perform(phone: phone, action: parsed, error: error)
        case (nil, let expect?):
            // Only an `expect tone` may name the Bridge's speaker.
            let phoneText = try fields.required("phone", try fields.string("phone"))
            let phone = expect == "tone" && phoneText == "bridge" ? Scenario.bridgeSlot : try index(of: phoneText)
            let within = try fields.count("within_ms") ?? 10_000
            let what: Expectation
            switch expect {
            case "registration":
                let state = try fields.required("state", try fields.string("state"))
                guard Names.registrationStates.contains(state) else {
                    throw ScenarioError(message: "unknown registration state \"\(state)\"")
                }
                what = .registration(state)
            case "call":
                let state = try fields.required("state", try fields.string("state"))
                guard Names.callStates.contains(state) else {
                    throw ScenarioError(message: "unknown call state \"\(state)\"")
                }
                var ends: EndSpec?
                if let end = fields.take("end") { ends = try endSpec(end) }
                what = .call(
                    state: state, video: try fields.bool("video"), held: try fields.bool("held"),
                    remoteHeld: try fields.bool("remote_held"), ends: ends)
            case "media":
                what = .media(
                    audioFramesMin: try fields.count("audio_frames_min") ?? 0,
                    picturesMin: try fields.count("pictures_min") ?? 0)
            case "tone":
                let hz = try fields.required("hz", try fields.count("hz"))
                guard (1...3999).contains(hz) else { throw ScenarioError(message: "field \"hz\" is \(hz), not from 1 to 3999") }
                let present = try fields.required("present", try fields.bool("present"))
                let window = try fields.count("window_ms") ?? 500
                guard (400...5000).contains(window) else {
                    throw ScenarioError(message: "field \"window_ms\" is \(window), not from 400 to 5000")
                }
                what = .tone(hz: hz, present: present, windowMilliseconds: window)
            case "text":
                let (from, text) = (try fields.string("from"), try fields.string("text"))
                what = .text(
                    from: try index(of: try fields.required("from", from)), text: try fields.required("text", text),
                    encrypted: try fields.bool("encrypted") ?? false)
            case "delivered": what = .delivered
            case "leg":
                let mode = try fields.required("mode", try fields.string("mode"))
                guard Names.legModes.contains(mode) else { throw ScenarioError(message: "unknown mode \"\(mode)\"") }
                what = .leg(mode)
            default: throw ScenarioError(message: "unknown expect \"\(expect)\"")
            }
            try fields.finish()
            return .expect(phone: phone, what: what, withinMilliseconds: within)
        default:
            throw ScenarioError(message: "a step has exactly one of \"do\" and \"expect\"")
        }
    }
}

// MARK: - The server and the run

struct ConformanceServer: Sendable {
    var host: String
    var port: UInt16
    /// `testproxy` or `pbx`.
    var kind: String
    /// The user and password of phones `a`, `b`, `c`, `d` (2 to 4 of them).
    var users: [(name: String, password: String)]

    /// A server that is never reached: for the scenarios that start no phone.
    static let unused = ConformanceServer(
        host: "127.0.0.1", port: 9, kind: "testproxy", users: [("a", "x"), ("b", "x")])
}

enum ConformanceEnvironment {
    case absent
    case invalid(String)
    case server(ConformanceServer)

    /// `.absent` when none of the three variables is set; `.invalid` when they are set and cannot be played
    /// on (an unknown server kind fails the run before anything is played, it does not skip every scenario).
    /// On the test proxy, which takes any user name, the phones get a `4` before their names: `swift test` runs
    /// the other targets' live tests with their own names at the same time. The PBX has only its own accounts.
    static func load(_ environment: [String: String]) -> ConformanceEnvironment {
        let names = ["WISESIP_TEST_SERVER", "WISESIP_TEST_SERVER_KIND", "WISESIP_TEST_USERS"]
        guard names.contains(where: { !(environment[$0] ?? "").isEmpty }) else { return .absent }
        guard let address = environment[names[0]], !address.isEmpty else {
            return .invalid("\(names[0]) is not set")
        }
        guard let kind = environment[names[1]], !kind.isEmpty else {
            return .invalid("\(names[1]) is not set (testproxy or pbx)")
        }
        guard Names.serverKinds.contains(kind) else {
            return .invalid("\(names[1]) is \"\(kind)\", not testproxy or pbx")
        }
        guard let colon = address.lastIndex(of: ":"), let port = UInt16(address[colon...].dropFirst()) else {
            return .invalid("\(names[0]) is \"\(address)\", not host:port")
        }
        var users: [(name: String, password: String)] = []
        for entry in (environment[names[2]] ?? "").split(separator: ",", omittingEmptySubsequences: false) {
            guard let separator = entry.firstIndex(of: ":"), separator != entry.startIndex else {
                return .invalid("\(names[2]) has \"\(entry)\", which is not user:password")
            }
            users.append((String(entry[..<separator]), String(entry[separator...].dropFirst())))
        }
        guard (2...4).contains(users.count) else {
            return .invalid("\(names[2]) needs 2 to 4 user:password pairs, it has \(users.count)")
        }
        let own = kind == "testproxy" ? users.map { ("4" + $0.name, $0.password) } : users
        return .server(ConformanceServer(host: String(address[..<colon]), port: port, kind: kind, users: own))
    }
}

enum Outcome {
    case pass, skip(String), fail(String)
}

@MainActor enum ScenarioRunner {
    /// Plays one scenario against `server`: refused (FAIL) when its text is malformed, skipped when its
    /// `servers` lack the run's kind, played otherwise.
    static func run(_ text: String, server: ConformanceServer) async -> Outcome {
        let scenario: Scenario
        do { scenario = try Scenario.parse(text) } catch { return .fail(error.message) }
        guard scenario.servers.contains(server.kind) else {
            return .skip("servers \(scenario.servers) lack \"\(server.kind)\"")
        }
        if let why = await Player(scenario: scenario, server: server).play() { return .fail(why) }
        return .pass
    }

    /// A run is good when no scenario failed and at least one passed.
    static func isGood(_ outcomes: [Outcome]) -> Bool {
        var passed = 0
        for outcome in outcomes {
            switch outcome {
            case .pass: passed += 1
            case .skip: break
            case .fail: return false
            }
        }
        return passed > 0
    }
}

// MARK: - Playing

/// The user of a sender: `sip:1002@host` (a plain message) and `1002@host` (an end-to-end text) both give `1002`.
func userOf(_ from: String) -> String {
    var rest = Substring(from)
    if let colon = rest.firstIndex(of: ":"), ["sip", "sips"].contains(rest[..<colon].lowercased()) {
        rest = rest[rest.index(after: colon)...]
    }
    return String(rest.prefix { $0 != "@" && $0 != ";" })
}

func phoneName(_ index: Int) -> String { ["a", "b", "c", "d"][index] }

func registrationName(_ registration: Phone.Registration) -> String {
    switch registration {
    case .registering: "registering"
    case .registered: "registered"
    case .failed: "failed"
    case .lost: "lost"
    case .stopped: "stopped"
    }
}

func callStateName(_ state: Call.State) -> String {
    switch state {
    case .calling: "calling"
    case .ringing: "ringing"
    case .incoming: "incoming"
    case .active: "active"
    case .ended: "ended"
    }
}

/// What `expect media` counts, as conformance/README.md defines it: the deliveries of received audio to the
/// phone's audio tap, and the pictures a call's `videoFrames` gave.
/// The audio a tap gave, for `expect tone`: every delivery counts (silence too), the newest ten seconds or so are kept.
final class ToneRecorder: @unchecked Sendable {
    private let lock = NSLock()
    private var samples: [Int16] = []
    private var total = 0
    private var rate = 0

    /// How many samples have been received so far.
    var received: Int { lock.withLock { total } }

    func append(_ buffer: AVAudioPCMBuffer) {
        guard let channel = buffer.int16ChannelData?[0], buffer.frameLength > 0 else { return }
        append(Array(UnsafeBufferPointer(start: channel, count: Int(buffer.frameLength))), rate: Int(buffer.format.sampleRate))
    }

    func append(_ new: [Int16], rate newRate: Int) {
        lock.withLock {
            if newRate != rate { samples.removeAll() }
            rate = newRate
            samples.append(contentsOf: new)
            total += new.count
            if samples.count > rate * 12 { samples.removeFirst(samples.count - rate * 10) }
        }
    }

    /// The newest `milliseconds` of audio when that much has been received since the count was `mark`;
    /// otherwise nil, with how much has been received since.
    func window(milliseconds: Int, since mark: Int) -> (samples: [Int16], rate: Int)? {
        lock.withLock {
            let wanted = rate * milliseconds / 1000
            guard rate > 0, total - mark >= wanted, samples.count >= wanted else { return nil }
            return (Array(samples.suffix(wanted)), rate)
        }
    }

    func milliseconds(since mark: Int) -> Int { lock.withLock { rate > 0 ? (total - mark) * 1000 / rate : 0 } }
}

final class MediaTally: @unchecked Sendable {
    let recorder = ToneRecorder()
    private let lock = NSLock()
    private var audioDeliveries = 0
    private var pictureCounts: [UInt64: Int] = [:]

    var audioFrames: Int { lock.withLock { audioDeliveries } }
    func pictures(of call: UInt64) -> Int { lock.withLock { pictureCounts[call, default: 0] } }

    /// One delivery to the tap (called on a media thread of the Core).
    func audioArrived(_ buffer: AVAudioPCMBuffer) {
        recorder.append(buffer)
        guard let samples = buffer.int16ChannelData?[0] else { return }
        for index in 0..<Int(buffer.frameLength) where samples[index] != 0 {
            lock.withLock { audioDeliveries += 1 }
            return
        }
    }

    /// The pictures of every call so far.
    var allPictures: [UInt64: Int] { lock.withLock { pictureCounts } }

    func pictureArrived(call: UInt64) { lock.withLock { pictureCounts[call, default: 0] += 1 } }
}

/// One of the two phones of a scenario, and what the runner has seen of it: the calls it knows (an ended
/// call leaves `Phone.calls`, so the runner keeps its own), the registrations it showed, and the states
/// each call showed, in order.
@MainActor final class Slot {
    let index: Int
    var name: String { phoneName(index) }
    /// The newest mode the Bridge gave this phone's leg (`Accounts` events); nil until it has given one.
    var leg: String?
    private(set) var phone: Phone?
    private(set) var stopped = false
    private(set) var calls: [UInt64: Call] = [:]
    private(set) var registrations: [String] = []
    private(set) var callStates: [UInt64: [String]] = [:]
    /// The messages the phone's `messages` gave, and the ids of the end-to-end texts the far end decrypted.
    private(set) var texts: [IncomingMessage] = []
    private(set) var deliveredIDs: Set<MessageID> = []
    /// The newest text the phone sent, as the receipt of the PBX named it.
    var lastText: (id: MessageID, encrypted: Bool)?
    private var drain: Task<Void, Never>?
    private var messageDrain: Task<Void, Never>?
    private var pictureTasks: [UInt64: Task<Void, Never>] = [:]
    /// What the SDK's taps gave this phone: the audio tap (`onAudio`) and each call's `videoFrames`.
    let tally = MediaTally()

    init(index: Int) { self.index = index }

    func attach(_ phone: Phone) {
        self.phone = phone
        phone.onAudio = { [tally] buffer in tally.audioArrived(buffer) }
        drain = Task { [weak self] in
            for await call in phone.incomingCalls { self?.know(call) }
        }
        messageDrain = Task { [weak self] in
            for await event in phone.messages {
                switch event {
                case .received(let message): self?.texts.append(message)
                case .delivered(let id): self?.deliveredIDs.insert(id)
                case .trusted, .keyChanged, .undecryptable: break
                }
            }
        }
        sync()
        watch()
    }

    func know(_ call: Call) {
        remember(call)
        sync()
    }

    /// Keeps the call, and counts the pictures its `videoFrames` gives from now on.
    private func remember(_ call: Call) {
        calls[call.id] = call
        guard pictureTasks[call.id] == nil else { return }
        let frames = call.videoFrames
        let id = call.id
        let tally = tally
        pictureTasks[id] = Task.detached {
            for await _ in frames { tally.pictureArrived(call: id) }
        }
    }

    func markStopped() { stopped = true }

    /// The call with the highest id the phone has been told about or has dialled.
    var newest: Call? { calls.keys.max().flatMap { calls[$0] } }

    /// Takes what the phone shows now.
    func sync() {
        guard let phone else { return }
        for call in phone.calls { remember(call) }
        let registration = registrationName(phone.registration)
        if registrations.last != registration { registrations.append(registration) }
        for (id, call) in calls {
            let state = callStateName(call.state)
            if callStates[id, default: []].last != state { callStates[id, default: []].append(state) }
        }
    }

    /// Notes every change of the registration and of the calls' states (the properties are observable).
    private func watch() {
        guard let phone else { return }
        withObservationTracking {
            _ = phone.registration
            _ = phone.calls
            for call in calls.values { _ = call.state }
        } onChange: { [weak self] in
            Task { @MainActor in
                self?.sync()
                self?.watch()
            }
        }
    }

    func finishDrain() async {
        await drain?.value
        // The phone has stopped: nothing more comes, and what is unread is not looked at.
        messageDrain?.cancel()
    }
}

/// The order of one `Accounts`' events (R7 of specs/multi-account/m5-sdks.md): nothing about a call follows its end.
/// The events are only recorded as they are read (a consumer may lag, so the state a `Call` shows when an event is
/// read says nothing about when it was sent); `judge` runs once, at the end, on the calls' final states.
struct EndOrder {
    enum Seen { case call, mode }
    struct Final { var ended: Bool; var mode: Accounts.Mode }
    private var seen: [(call: String, kind: Seen)] = []

    /// `call` names the account and the call id.
    mutating func record(_ call: String, _ kind: Seen) { seen.append((call, kind)) }

    /// Why the record breaks the order; nil when it does not. For each call that ended: no mode event comes after
    /// its last `.call` event (the ended one), and its final mode is idle. What this cannot see: a second `.call`
    /// event after the ended one looks like an earlier one, and a mode event is not told from the ended event by time.
    func judge(_ finals: [String: Final]) -> String? {
        for call in finals.keys.sorted() {
            guard let final = finals[call], final.ended else { continue }
            if let last = seen.last(where: { $0.call == call }), last.kind == .mode {
                return "call \(call): a mode event follows its end"
            }
            if final.mode != .idle { return "call \(call): its mode is \(final.mode) at its end, not idle" }
        }
        return nil
    }

    @Test func aConsumerThatLagsDoesNotTurnAnEarlierEventIntoTheEnd() {
        // Events of one call, read after it had ended: the call shows the ended state for every one of them.
        var order = EndOrder()
        order.record("a/1", .call)
        order.record("a/1", .mode)
        order.record("a/1", .call)
        #expect(order.judge(["a/1": Final(ended: true, mode: .idle)]) == nil)
    }

    @Test func aModeEventAfterTheEndAndAModeThatOutlivesItAreViolations() {
        var order = EndOrder()
        order.record("a/1", .call)
        order.record("b/1", .call)
        order.record("a/1", .call)  // a/1 ended
        #expect(order.judge(["a/1": Final(ended: true, mode: .idle), "b/1": Final(ended: false, mode: .merged)]) == nil)
        order.record("a/1", .mode)
        #expect(order.judge(["a/1": Final(ended: true, mode: .idle)]) == "call a/1: a mode event follows its end")
        #expect(order.judge(["a/1": Final(ended: false, mode: .idle)]) == nil)  // not ended: nothing to say
        #expect(
            EndOrder().judge(["b/1": Final(ended: true, mode: .merged)]) == "call b/1: its mode is merged at its end, not idle")
    }
}

@MainActor final class Player {
    let scenario: Scenario
    let server: ConformanceServer
    private let slots = (0..<4).map { Slot(index: $0) }
    /// The scenario's one Bridge (`Accounts`), the phones that are its legs, and what its speaker gave.
    private var accounts: Accounts?
    private var bridgePhones: [Int] = []
    private let bridgeAudio = ToneRecorder()
    private var legTask: Task<Void, Never>?
    /// What the Bridge's `Accounts` events recorded, and the calls they named (judged at the end, see EndOrder).
    private var endOrder = EndOrder()
    private var eventCalls: [String: Call] = [:]

    private func recordEnd(_ name: String, _ call: Call, _ kind: EndOrder.Seen) {
        endOrder.record(name, kind)
        eventCalls[name] = call
    }
    /// The rates (Hz) the tone judgements were made at; the README's 8 kHz is the one not named in the report.
    private var toneRates: Set<Int> = []

    init(scenario: Scenario, server: ConformanceServer) {
        self.scenario = scenario
        self.server = server
    }

    /// Why the scenario fails; nil when it holds.
    func play() async -> String? {
        // A phone with no user cannot be played: a setup failure, before anything is played.
        for (index, step) in scenario.steps.enumerated() {
            if let missing = step.phones.first(where: { $0 >= server.users.count }) {
                return "setup: step \(index + 1): phone \(phoneName(missing)) has no user "
                    + "(WISESIP_TEST_USERS holds \(server.users.count))"
            }
        }
        var failure: String?
        for (index, step) in scenario.steps.enumerated() {
            failure = await run(step, number: index + 1)
            if failure != nil { break }
        }
        // The end of every scenario: stop every phone still running, then the call invariant.
        // The phones, then the Bridge. `Accounts.stop` stops its own phones and does not report what the Bridge
        // answered to `ws_bridge_stop`, so that check of the README is not made here.
        for slot in slots where !bridgePhones.contains(slot.index) { await stopIfRunning(slot) }
        if let accounts {
            await accounts.stop()
            for slot in slots where bridgePhones.contains(slot.index) && slot.phone != nil && !slot.stopped {
                slot.markStopped()
                slot.sync()
                await slot.finishDrain()
            }
        }
        // Events not yet read are read before the check: `Accounts.stop` finished the stream.
        await legTask?.value
        legTask?.cancel()
        // The report line names a tone rate other than 8 kHz (the Bridge's speaker here is 48 kHz).
        let others = toneRates.filter { $0 != 8000 }.sorted()
        if !others.isEmpty {
            print("CONFORMANCE \(scenario.name) tone judged at \(others.map { "\($0) Hz" }.joined(separator: ", "))")
        }
        if let failure { return failure }
        let finals = eventCalls.mapValues { call -> EndOrder.Final in
            if case .ended = call.state { return .init(ended: true, mode: call.mode) }
            return .init(ended: false, mode: call.mode)
        }
        if let broken = endOrder.judge(finals) { return "end of scenario: \(broken)" }
        if let never = bridgePhones.first(where: { slots[$0].phone == nil }) {
            return "end of scenario: the bridge names phone \(phoneName(never)), which was never started"
        }
        for slot in slots {
            if let why = invariant(of: slot) { return "end of scenario: \(why)" }
        }
        return nil
    }

    private func stopIfRunning(_ slot: Slot) async {
        guard let phone = slot.phone, !slot.stopped else { return }
        await phone.stop()
        slot.markStopped()
        slot.sync()
        await slot.finishDrain()
    }

    // MARK: Steps

    private func run(_ step: Step, number: Int) async -> String? {
        let at = { (why: String) in "step \(number): \(why)" }
        switch step {
        case .perform(let phone, let action, let error):
            return await perform(action, on: slots[phone], wanting: error).map(at)
        case .expect(let phone, let what, let within):
            if phone == Scenario.bridgeSlot, case .tone(let hz, let present, let window) = what {
                guard accounts != nil else { return at("no bridge has been started") }
                return await tone(
                    bridgeAudio, hz: hz, present: present, window: window, within: within, who: "the bridge"
                ).map(at)
            }
            return await expect(what, on: slots[phone], within: within).map(at)
        case .bridge(let phones, let toneHz, let error):
            return startBridge(phones: phones, toneHz: toneHz, wanting: error).map(at)
        }
    }

    private enum Running {
        case failure(String)
        case success(Phone)
    }

    private func running(_ slot: Slot) -> Running {
        guard let phone = slot.phone else { return .failure("phone \(slot.name) has not been started") }
        return slot.stopped ? .failure("phone \(slot.name) has been stopped") : .success(phone)
    }

    /// The step's verdict on what the command answered: nil when it answered what the scenario wants.
    private func check(_ got: PhoneError?, wanting want: PhoneError?, _ what: String, _ slot: Slot) -> String? {
        verdict(got, wanting: want, "\(what) on phone \(slot.name)")
    }

    private func verdict(_ got: PhoneError?, wanting want: PhoneError?, _ what: String) -> String? {
        if got == want { return nil }
        let name = { (error: PhoneError?) in error.map(Names.name(of:)) ?? "ok" }
        return "\(what): answered \(name(got)), wanted \(name(want))"
    }

    /// A `send_text` step: met when the PBX has answered the text with a 2xx, within 10 s.
    private func sendText(
        _ text: String, to peer: String, encrypted: Bool, from slot: Slot, _ phone: Phone, wanting want: PhoneError?
    ) async -> String? {
        let receipt: MessageReceipt?
        do {
            receipt = try await withThrowingTaskGroup(of: MessageReceipt?.self) { group in
                group.addTask {
                    encrypted
                        ? try await phone.sendMessage(to: peer, text: text)
                        : try await phone.sendMessage(
                            to: peer, contentType: "text/plain; charset=UTF-8", body: Data(text.utf8))
                }
                group.addTask {
                    try await Task.sleep(for: .seconds(10))
                    return nil
                }
                defer { group.cancelAll() }
                return try await group.next() ?? nil
            }
        } catch let error as PhoneError {
            return check(error, wanting: want, "send_text", slot)
        } catch let failure as MessageFailure {
            return "the text of phone \(slot.name) was not taken: status \(failure.status.map(String.init) ?? "none"), \(failure.reason)"
        } catch {
            return "the text of phone \(slot.name) failed: \(error)"
        }
        if let want { return verdict(nil, wanting: want, "send_text on phone \(slot.name)") }
        guard let receipt else { return "the text of phone \(slot.name) got no answer within 10000 ms" }
        guard (200..<300).contains(receipt.status) else {
            return "the text of phone \(slot.name) was not taken: status \(receipt.status), answered outside 2xx"
        }
        slot.lastText = (receipt.id, encrypted)
        return nil
    }

    /// The phones of a `bridge` step share one `Accounts` whose microphone is the tone (silent with none).
    private func startBridge(phones: [Int], toneHz: UInt32?, wanting want: PhoneError?) -> String? {
        var got: PhoneError?
        do {
            let hub = try Accounts(media: .synthetic, microphoneToneHz: toneHz ?? 0)
            let audio = bridgeAudio
            hub.onAudio = { buffer in audio.append(buffer) }
            accounts = hub
            bridgePhones = phones
            legTask = Task { [weak self] in
                for await event in hub.events {
                    let name = "\(event.account.user)@\(event.account.domain)/"
                    switch event.kind {
                    case .incoming(let call), .call(let call): self?.recordEnd(name + "\(call.id)", call, .call)
                    case .mode(let call, _): self?.recordEnd(name + "\(call.id)", call, .mode)
                    case .registration, .message: break
                    }
                    guard case .mode(_, let mode) = event.kind else { continue }
                    self?.legChanged(of: event.account, to: mode)
                }
            }
        } catch { got = error }
        return verdict(got, wanting: want, "bridge")
    }

    private func legChanged(of account: Phone.Account, to mode: Accounts.Mode) {
        let name =
            switch mode {
            case .idle: "idle"
            case .held: "held"
            case .private: "private"
            case .merged: "merged"
            }
        for slot in slots where slot.phone?.account?.user == account.user && slot.phone?.account?.domain == account.domain {
            slot.leg = name
        }
    }

    /// A Bridge command on the newest calls of `phones`: `Accounts` takes calls, the Core's command takes legs.
    private func bridgeCommand(_ action: Action, phones: [Int], wanting want: PhoneError?) -> String? {
        let what: String
        switch action {
        case .merge: what = "merge"
        case .split: what = "split"
        case .focus: what = "focus"
        default: what = "bridge_hold"
        }
        guard let accounts else { return "\(what): no bridge has been started" }
        var calls: [Call] = []
        var noCall = false
        for index in phones {
            let slot = slots[index]
            switch running(slot) {
            case .failure(let why): return why
            case .success:
                // A phone with no call has no leg to command: the Core answers `wrong_state`.
                if let call = slot.newest { calls.append(call) } else { noCall = true }
            }
        }
        var got: PhoneError?
        if noCall { return verdict(.wrongState, wanting: want, "\(what) on phone \(slots[phones.first ?? 0].name)") }
        do {
            switch action {
            case .merge: try accounts.merge(calls)
            case .split: try accounts.split(calls[0])
            case .focus: try accounts.focus(calls[0])
            default: try accounts.hold(calls[0])
            }
        } catch { got = error }
        return verdict(got, wanting: want, "\(what) on phone \(slots[phones.first ?? 0].name)")
    }

    private func perform(_ action: Action, on slot: Slot, wanting want: PhoneError?) async -> String? {
        switch action {
        case .wait(let milliseconds):
            try? await Task.sleep(for: .milliseconds(milliseconds))
            return nil
        case .merge(let phones): return bridgeCommand(action, phones: phones, wanting: want)
        case .split, .focus, .bridgeHold: return bridgeCommand(action, phones: [slot.index], wanting: want)
        case .sendText(let to, let text, let encrypted):
            switch running(slot) {
            case .failure(let why): return why
            case .success(let phone):
                return await sendText(text, to: server.users[to].name, encrypted: encrypted, from: slot, phone, wanting: want)
            }
        case .start(let refused, let toneHz, let e2e):
            if slot.phone != nil { return "phone \(slot.name) is started twice" }
            let (user, password) = refused ? ("9999", "wrong") : server.users[slot.index]
            let account = Phone.Account(
                user: user, password: password, domain: server.host, port: server.port, transport: .udp)
            var got: PhoneError?
            do {
                if bridgePhones.contains(slot.index) {
                    // The Bridge's microphone is this phone's: `tone_hz` and the inputs do not apply.
                    guard let accounts else { return "phone \(slot.name) is on a bridge that has not been started" }
                    if e2e { return "phone \(slot.name) is on a bridge: e2e does not apply" }
                    slot.attach(try accounts.add(account))
                } else {
                    // A fresh key and no saved state: a new identity. The scenario never restarts a phone, so nothing is kept.
                    let endToEnd = e2e ? EndToEnd(key: Data((0..<32).map { _ in UInt8.random(in: 0...255) }), state: nil) { _ in } : nil
                    slot.attach(try Phone(account: account, media: .synthetic, toneHz: toneHz ?? 0, endToEnd: endToEnd))
                }
            } catch { got = error }
            return check(got, wanting: want, "start", slot)
        case .stop:
            switch running(slot) {
            case .failure(let why): return why
            case .success(let phone):
                // A stop cannot be refused: it has no answer.
                if let want { return "stop on phone \(slot.name): answered ok, wanted \(Names.name(of: want))" }
                await phone.stop()
                slot.markStopped()
                slot.sync()
                return nil
            }
        case .dial(let target, let video):
            switch running(slot) {
            case .failure(let why): return why
            case .success(let phone):
                var got: PhoneError?
                let to: String
                switch target {
                case .phone(let other): to = server.users[other].name
                case .literal(let literal): to = literal
                }
                do { slot.know(try phone.startCall(to: to, video: video)) } catch { got = error }
                return check(got, wanting: want, "dial", slot)
            }
        case .mute(let on), .camera(let on):
            switch running(slot) {
            case .failure(let why): return why
            case .success(let phone):
                let isMute: Bool
                if case .mute = action { isMute = true } else { isMute = false }
                if isMute { phone.isMuted = on } else { phone.isCameraEnabled = on }
                // The setters keep the old value when the Core refuses and do not say why, so a refusal is
                // seen as the value that stayed. It matches any error the scenario wants.
                let took = (isMute ? phone.isMuted : phone.isCameraEnabled) == on
                let name = isMute ? "mute (Phone.isMuted)" : "camera (Phone.isCameraEnabled)"
                if took, let want { return "\(name) on phone \(slot.name): answered ok, wanted \(Names.name(of: want))" }
                if !took, want == nil { return "\(name) on phone \(slot.name): the Core refused it, the value stayed \(!on)" }
                return nil
            }
        case .answer, .decline, .hangUp, .hold, .resume, .dtmf:
            if case .failure(let why) = running(slot) { return why }
            // With no call the Core is given id 0 and answers no_such_call; no Call exists to ask here.
            var got: PhoneError? = .noSuchCall
            if let call = slot.newest {
                got = nil
                do {
                    switch action {
                    case .answer(let video): try call.answer(video: video)
                    case .decline: try call.decline()
                    case .hangUp: try call.hangUp()
                    case .hold: try call.hold()
                    case .resume: try call.resume()
                    case .dtmf(let digits): try call.sendDTMF(digits)
                    default: break
                    }
                } catch { got = error }
            }
            return check(got, wanting: want, "\(action)", slot)
        }
    }

    private func describe(_ call: Call?) -> String {
        guard let call else { return "no call" }
        let end: String
        if case .ended(let ended) = call.state { end = Names.name(of: ended.kind) } else { end = "none" }
        return "state=\(callStateName(call.state)) video=\(call.hasVideo) held=\(call.isOnHold) "
            + "remote_held=\(call.isRemoteOnHold) end=\(end) sip_status=\(sipStatus(call))"
    }

    private func sipStatus(_ call: Call) -> String {
        if case .ended(let end) = call.state, let status = end.sipStatus { return "\(status)" }
        return "none"
    }

    /// Does the phone's newest call fit what an `expect call` asks for? The reason when it does not.
    private func misfit(
        _ call: Call?, state: String, video: Bool?, held: Bool?, remoteHeld: Bool?, ends: EndSpec?
    ) -> String? {
        guard let call else { return "no call yet" }
        if callStateName(call.state) != state { return "state is \(callStateName(call.state))" }
        if let video, call.hasVideo != video { return "video is \(call.hasVideo)" }
        if let held, call.isOnHold != held { return "held is \(call.isOnHold)" }
        if let remoteHeld, call.isRemoteOnHold != remoteHeld { return "remote_held is \(call.isRemoteOnHold)" }
        if let ends {
            guard case .ended(let end) = call.state else { return "end is none" }
            if !ends.accepts(end.kind, kind: server.kind) { return "end is \(Names.name(of: end.kind))" }
        }
        return nil
    }

    /// `expect tone`: the newest `window` ms of what the tap gave since the step began, judged as README.md says.
    private func tone(
        _ recorder: ToneRecorder, hz: Int, present: Bool, window: Int, within: Int, who: String
    ) async -> String? {
        let deadline = ContinuousClock.now + .milliseconds(within)
        let mark = recorder.received
        while true {
            let unmet: String
            if let heard = recorder.window(milliseconds: window, since: mark) {
                toneRates.insert(heard.rate)
                let power = Goertzel.power(heard.samples, hz: hz, rate: heard.rate)
                let holds = present ? power > Goertzel.present : power < Goertzel.absent
                if holds { return nil }
                unmet = "power at \(hz) Hz is \(power) over \(window) ms at \(heard.rate) Hz (wanted "
                    + (present ? "above \(Goertzel.present)" : "below \(Goertzel.absent)") + ")"
            } else {
                unmet = "\(recorder.milliseconds(since: mark)) ms of audio since the step began, a window needs \(window) ms"
            }
            if ContinuousClock.now >= deadline {
                return "expect tone \(hz) Hz \(present ? "present" : "absent") on \(who) not met within \(within) ms: \(unmet)"
            }
            try? await Task.sleep(for: .milliseconds(10))
        }
    }

    private func expect(_ what: Expectation, on slot: Slot, within: Int) async -> String? {
        if case .tone(let hz, let present, let window) = what {
            guard slot.phone != nil else { return "phone \(slot.name) has not been started" }
            return await tone(
                slot.tally.recorder, hz: hz, present: present, window: window, within: within, who: "phone \(slot.name)")
        }
        if case .leg = what, slot.phone == nil { return "phone \(slot.name) has not been started" }
        if case .text = what, slot.phone == nil { return "phone \(slot.name) has not been started" }
        if case .delivered = what {
            guard slot.phone != nil else { return "phone \(slot.name) has not been started" }
            guard let last = slot.lastText, last.encrypted else {
                return "phone \(slot.name) has sent no encrypted text to be delivered"
            }
        }
        let deadline = ContinuousClock.now + .milliseconds(within)
        var audioBaseline = 0
        var pictureBaselines: [UInt64: Int] = [:]
        if case .media = what {
            guard slot.phone != nil else { return "phone \(slot.name) has not been started" }
            slot.sync()
            audioBaseline = slot.tally.audioFrames
            pictureBaselines = slot.tally.allPictures
        }
        while true {
            slot.sync()
            let unmet: String?
            switch what {
            case .registration(let state):
                unmet = slot.registrations.contains(state) ? nil : "registrations so far: \(slot.registrations)"
            case .call(let state, let video, let held, let remoteHeld, let ends):
                if let ends, ends.list(for: server.kind) == nil {
                    return "no end for server \(server.kind)"
                }
                let call = slot.newest
                unmet = misfit(call, state: state, video: video, held: held, remoteHeld: remoteHeld, ends: ends)
                    .map { "\($0) (\(describe(call)))" }
            case .tone: unmet = nil  // played above
            case .text(let from, let text, let encrypted):
                let sender = server.users[from].name
                let body = Data(text.utf8)
                let arrived = slot.texts.contains {
                    userOf($0.from) == sender && $0.body == body && $0.isEncrypted == encrypted
                }
                unmet = arrived ? nil : "texts so far: \(slot.texts.count)"
            case .delivered:
                let id = slot.lastText?.id
                unmet = id.map { slot.deliveredIDs.contains($0) } == true ? nil : "text \(id?.rawValue ?? 0) is not delivered yet"
            case .leg(let mode):
                unmet = slot.leg == mode ? nil : "the newest mode is \(slot.leg ?? "none yet")"
            case .media(let audioMin, let picturesMin):
                // Since the step began: the audio tap's non-zero deliveries, the newest call's pictures.
                let audio = slot.tally.audioFrames - audioBaseline
                let pictures = slot.newest.map { slot.tally.pictures(of: $0.id) - (pictureBaselines[$0.id] ?? 0) } ?? 0
                unmet =
                    audio >= audioMin && pictures >= picturesMin
                    ? nil
                    : "audio frames \(audio) of \(audioMin), pictures \(pictures) of \(picturesMin)"
            }
            guard let unmet else { return nil }
            if ContinuousClock.now >= deadline {
                return "expect \(what) on phone \(slot.name) not met within \(within) ms: \(unmet)"
            }
            try? await Task.sleep(for: .milliseconds(10))
        }
    }

    // MARK: The call invariant

    /// Every call the phone knew ended, and each ended once and last; the phone stopped and holds no call.
    /// (The reference runner reads the Core's events; this one reads the states the SDK showed.)
    private func invariant(of slot: Slot) -> String? {
        guard let phone = slot.phone else { return nil }
        slot.sync()
        // A stop after a failed or lost registration keeps the failure on the phone, so it also ends a phone.
        if !slot.stopped || !["stopped", "failed", "lost"].contains(slot.registrations.last ?? "") {
            return "phone \(slot.name): registration ended as \(slot.registrations.last ?? "nothing"), not stopped"
        }
        if !phone.calls.isEmpty { return "phone \(slot.name): \(phone.calls.count) calls are left in calls" }
        for (id, states) in slot.callStates.sorted(by: { $0.key < $1.key }) {
            let ended = states.filter { $0 == "ended" }.count
            if ended != 1 || states.last != "ended" {
                return "phone \(slot.name): call \(id) showed \(states): \(ended) ended and "
                    + (states.last == "ended" ? "ended last" : "ended not last")
            }
        }
        return nil
    }
}
