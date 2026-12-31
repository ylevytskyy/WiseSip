import Foundation
import Testing
import WiseSip
@testable import MessengerKit

@Suite struct LaunchOptionsTests {
    private func parse(_ arguments: [String]) throws -> LaunchOptions {
        try #require(try LaunchOptions.parse(arguments), "launch options are honoured in a Debug build")
    }

    /// The error `parse` throws for the arguments (the test fails when it throws none).
    private func rejection(_ arguments: [String]) -> LaunchOptionsError? {
        do { _ = try LaunchOptions.parse(arguments); return nil } catch let error as LaunchOptionsError { return error } catch { return nil }
    }

    @Test func everyOptionIsRead() throws {
        let options = try parse([
            "--data-dir", "/tmp/run-1", "--account", "1211:test1211@127.0.0.1:5071", "--transport", "tls",
            "--ca-file", "/tmp/ca.pem", "--synthetic", "--appearance", "dark", "--lang", "uk",
            "--media-encryption", "required", "--key-exchange", "dtls", "--ice", "relayOnly", "--turn", "anna:turn-word@192.0.2.7:3479",
            "--follow-network",
        ])
        #expect(options.followNetwork)
        #expect(options.mediaEncryption == .required)
        #expect(options.keyExchange == .dtls)
        #expect(options.ice == .relayOnly)
        #expect(options.turn == LaunchOptions.Account(user: "anna", password: "turn-word", host: "192.0.2.7", port: 3479))
        #expect(options.iceServers == [Phone.ICEServer(.turnUDP, host: "192.0.2.7", port: 3479, user: "anna", password: "turn-word")])
        #expect(options.dataDir == "/tmp/run-1")
        #expect(options.account == LaunchOptions.Account(user: "1211", password: "test1211", host: "127.0.0.1", port: 5071))
        #expect(options.transport == .tls)
        #expect(options.caFile == "/tmp/ca.pem")
        #expect(options.synthetic)
        #expect(options.appearance == .dark)
        #expect(options.lang == "uk")
    }

    @Test func noArgumentsGiveEmptyOptions() throws {
        #expect(try parse([]) == LaunchOptions())
        #expect(try parse([]).isEmpty)
        #expect(try parse([]).iceServers.isEmpty)
        #expect(try parse(["--synthetic"]).isEmpty == false)
    }

    @Test func aPasswordMayHoldColonsAndAtSigns() throws {
        // The host and port are what follows the LAST at sign; the user is what precedes the FIRST colon.
        let account = try #require(try parse(["--account", "u:p@ss:w@rd@pbx.example:5061"]).account)
        #expect(account == LaunchOptions.Account(user: "u", password: "p@ss:w@rd", host: "pbx.example", port: 5061))
    }

    @Test(arguments: [
        ["--media-encryption", "on"], ["--key-exchange", "zrtp"], ["--ice", "relay-only"], ["--turn", "anna@192.0.2.7:3478"],
        ["--transport", "ws"], ["--appearance", "sepia"], ["--lang", "fr"], ["--account", "nopassword@host:1"],
        ["--account", "u:p@host:0"], ["--account", "u:p@host:70000"], ["--account", "u:p@host"], ["--account", "u:@host:5071"],
    ]) func aBadValueIsRejected(_ arguments: [String]) {
        #expect(rejection(["--synthetic"] + arguments) == .badValue(option: arguments[0]))
    }

    @Test func aMissingValueAtTheEndIsRejected() {
        #expect(rejection(["--synthetic", "--data-dir"]) == .missingValue(option: "--data-dir"))
    }

    @Test func anOptionsValueThatStartsWithTwoDashesIsRejectedNotSwallowed() {
        #expect(rejection(["--data-dir", "--synthetic"]) == .missingValue(option: "--data-dir"))
        #expect(rejection(["--account", "--synthetic"]) == .missingValue(option: "--account"))
        #expect(rejection(["--script", "--quit"]) == .missingValue(option: "--script"))
    }

    @Test func anUnknownOptionOrStrayArgumentIsRejected() {
        #expect(rejection(["--synthetic", "--bogus"]) == .unknownOption(position: 1))
        #expect(rejection(["stray"]) == .unknownOption(position: 0))
    }

    @Test func theSystemsArgumentDomainPairsAreSkipped() throws {
        // Xcode runs a Debug macOS app with "-NSDocumentRevisionsDebugMode YES"; a single-dash pair belongs to UserDefaults.
        let options = try #require(try LaunchOptions.parse(["-NSDocumentRevisionsDebugMode", "YES", "--synthetic", "-AppleLanguages", "(uk)"]))
        #expect(options.synthetic)
        #expect(try LaunchOptions.parse(["-NSDocumentRevisionsDebugMode", "YES"])?.isEmpty == true)
        #expect(rejection(["-NSDocumentRevisionsDebugMode"]) == .missingValue(option: "-NSDocumentRevisionsDebugMode"))
    }

    @Test func aLaterBadAccountDoesNotKeepAnEarlierGoodOne() {
        #expect(rejection(["--account", "u:p@host:1", "--account", "u:p@host:0"]) == .badValue(option: "--account"))
    }

    @Test func aBadTransportAfterAGoodOneIsRejected() {
        #expect(rejection(["--transport", "tls", "--transport", "ws"]) == .badValue(option: "--transport"))
    }

    @Test func anErrorNeverHoldsThePassword() {
        let cases: [[String]] = [
            ["--account", "u:SECRETpw@host"], ["--account", "u:SECRETpw@host:0"], ["--account", "u:SECRETpw@host:1", "--bogus"],
            ["SECRETpw"], ["--account", "u:SECRETpw@host:1", "--script", "SECRETpw"], ["--data-dir", "--account", "u:SECRETpw@h:1"],
        ]
        for arguments in cases {
            let error = rejection(arguments)
            #expect(error != nil)
            let shown = String(describing: error as Any) + String(reflecting: error as Any) + (error?.description ?? "")
            #expect(!shown.contains("SECRETpw"))
        }
    }

    @Test func anEmptyPasswordIsRejected() {
        #expect(LaunchOptions.Account("u:@host:5071") == nil)
        #expect(rejection(["--account", "u:@host:5071"]) == .badValue(option: "--account"))
    }

    @Test func theAccountNeverShowsItsPassword() {
        let account = LaunchOptions.Account(user: "1211", password: "SECRETpw", host: "h", port: 5071)
        var dumped = ""
        dump(account, to: &dumped)
        let options = { var o = LaunchOptions(); o.account = account; return o }()
        let texts = [account.description, account.debugDescription, "\(account)", String(reflecting: account), dumped,
                     String(describing: options), String(reflecting: options), "\(options)"]
        for text in texts { #expect(!text.contains("SECRETpw")) }
        #expect(account.description == "1211:<password>@h:5071")
    }

    @Test func theScriptStepsAreReadInOrder() throws {
        let script = "wait=1.5,text=1212:Привіт 👋: ok,call=1212,call-audio=1213,answer,hang-up,accept-key=1212,open=1213,"
            + "screen=calls,screen=chats,screen=conversation,screen=contact,wait=0,quit"
        #expect(try parse(["--script", script]).script == [
            .wait(1.5), .text(peer: "1212", text: "Привіт 👋: ok"), .call(peer: "1212", video: true),
            .call(peer: "1213", video: false), .answer, .hangUp, .acceptKey(peer: "1212"), .open(peer: "1213"),
            .screen(.calls), .screen(.chats), .screen(.conversation), .screen(.contact), .wait(0), .quit,
        ])
    }

    @Test(arguments: ["wait=-1", "wait=abc", "wait=7200", "text=1212", "text=:x", "text=1212:", "call=", "screen=nowhere", "dance", "answer=1"])
    func anUnknownOrMalformedStepRejectsTheScript(_ step: String) {
        #expect(rejection(["--script", "wait=1,\(step),quit"]) == .badScriptStep(position: 1))
    }

    @Test func theSeedAndTheShotsDirectoryAreRead() throws {
        let options = try parse(["--seed", "--shots-dir", "/tmp/shots"])
        #expect(options.seed)
        #expect(options.shotsDir == "/tmp/shots")
        #expect(!(try parse(["--synthetic"])).seed)
        #expect(rejection(["--shots-dir"]) == .missingValue(option: "--shots-dir"))
    }

    @Test func aScreenshotStepNamesTheShot() throws {
        #expect(try parse(["--script", "screenshot=chat-list,wait=1,screenshot=active-call"]).script
            == [.screenshot(name: "chat-list"), .wait(1), .screenshot(name: "active-call")])
    }

    @Test(arguments: ["screenshot", "screenshot=", "screenshot=Chat List", "screenshot=../x", "screenshot=a/b"])
    func aScreenshotNameThatIsNotAFileNameRejectsTheScript(_ step: String) {
        #expect(rejection(["--script", "wait=1,\(step)"]) == .badScriptStep(position: 1))
    }

    @Test(arguments: ["wait=1,,quit", ",wait=1", "wait=1,", "wait=1,quit,,"])
    func anEmptyStepRejectsTheScript(_ script: String) {
        #expect(rejection(["--script", script]) != nil)
    }

    @Test func anEmptyStepIsNamedByItsPosition() {
        #expect(rejection(["--script", "wait=1,,quit"]) == .badScriptStep(position: 1))
    }

    @Test func aTypoedQuitIsNotDroppedSilently() {
        #expect(rejection(["--script", "wait=1,qiut"]) == .badScriptStep(position: 1))
    }

    @Test func theKeychainServiceIsTheAppsPlusTheDataDirectorysName() throws {
        let options = try parse(["--data-dir", "/tmp/messenger-live-1211-ab12/"])
        #expect(options.keychainService(base: "com.wisesip.messenger") == "com.wisesip.messenger.messenger-live-1211-ab12")
        #expect(LaunchOptions().keychainService(base: "com.wisesip.messenger") == "com.wisesip.messenger")
    }

    @Test func twoRunsNeverShareAKeychainService() throws {
        let one = try parse(["--data-dir", "/tmp/a/run-1"]).keychainService(base: "x")
        let two = try parse(["--data-dir", "/tmp/a/run-2"]).keychainService(base: "x")
        #expect(one != two)
    }

    // The automation lines carry a text's length (UTF-8 bytes) and the first 12 hex digits of its SHA-256, never the text.
    @Test func aTextIsShownAsLengthAndHash() {
        // SHA-256("abc") = ba7816bf 8f01cfea 414140de 5dae2223 b00361a3 96177a9c b410ff61 f20015ad (FIPS 180-2 example).
        #expect(AutomationLine.fingerprint("abc") == "len=3 sha=ba7816bf8f01")
        // "" has the well-known digest e3b0c442 98fc1c14.
        #expect(AutomationLine.fingerprint("") == "len=0 sha=e3b0c44298fc")
    }

    @Test func theLengthIsInBytesNotCharacters() {
        #expect(AutomationLine.fingerprint("Привіт 👋").hasPrefix("len=17 "))
    }

    @Test func linesHaveTheDocumentedShape() {
        #expect(AutomationLine.started(user: "1212") == "MESSENGER started 1212")
        #expect(AutomationLine.started(user: nil) == "MESSENGER started")
        #expect(AutomationLine.registered(user: "1211") == "MESSENGER registered 1211")
        #expect(AutomationLine.sent(id: 7, text: "abc") == "MESSENGER sent 7 len=3 sha=ba7816bf8f01")
        #expect(AutomationLine.sendFailed(reason: "keyChangePending") == "MESSENGER send-failed keyChangePending")
        #expect(AutomationLine.delivered(id: 7) == "MESSENGER delivered 7")
        #expect(AutomationLine.received(from: "1212", encrypted: true, text: "abc")
            == "MESSENGER received from=1212 encrypted=1 len=3 sha=ba7816bf8f01")
        #expect(AutomationLine.received(from: "1212", encrypted: false, text: "")
            == "MESSENGER received from=1212 encrypted=0 len=0 sha=e3b0c44298fc")
        #expect(AutomationLine.keyChanged(peer: "1212") == "MESSENGER key-changed 1212")
        #expect(AutomationLine.banner(peer: "1212", count: 1) == "MESSENGER banner 1212 count=1")
        #expect(AutomationLine.call(phase: "active", video: true) == "MESSENGER call active video=1")
        #expect(AutomationLine.call(phase: "ended", video: false) == "MESSENGER call ended video=0")
        #expect(AutomationLine.videoDecoded(30) == "MESSENGER video decoded=30")
        #expect(AutomationLine.screen("incoming-call") == "MESSENGER screen incoming-call")
    }

    @Test func aFailureReasonNeverBreaksTheLine() {
        // One line per event: a reason with a newline is folded to one line.
        #expect(AutomationLine.sendFailed(reason: "a\nb\r c") == "MESSENGER send-failed a b  c")
    }
}
