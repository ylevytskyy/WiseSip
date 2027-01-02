import AVFoundation
import Foundation
import Testing
import WiseSip

private let environment = ConformanceEnvironment.load(ProcessInfo.processInfo.environment)

private var hasServerInputs: Bool {
    if case .absent = environment { return false }
    return true
}

private let serverNote: Comment = "run through scripts/with-testproxy.sh to set WISESIP_TEST_SERVER"

/// `conformance/`, found from this file: platforms/swift/Tests/WiseSipConformanceTests/.
private func conformanceDirectory(file: String = #filePath) -> URL {
    URL(fileURLWithPath: file)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        .deletingLastPathComponent().deletingLastPathComponent()
        .appendingPathComponent("conformance", isDirectory: true)
}

private func fail(_ outcome: Outcome) -> String? {
    if case .fail(let why) = outcome { return why }
    return nil
}

private func skipped(_ outcome: Outcome) -> Bool {
    if case .skip = outcome { return true }
    return false
}

private func passed(_ outcome: Outcome) -> Bool {
    if case .pass = outcome { return true }
    return false
}

private func declineScenario(endOfA: String, servers: String = #"["testproxy", "pbx"]"#) -> String {
    """
    {"name": "decline", "servers": \(servers), "steps": [
      {"do": "start", "phone": "a"}, {"do": "start", "phone": "b"},
      {"expect": "registration", "phone": "a", "state": "registered"},
      {"expect": "registration", "phone": "b", "state": "registered"},
      {"do": "dial", "phone": "a", "to": "b", "video": true},
      {"expect": "call", "phone": "b", "state": "incoming"},
      {"do": "decline", "phone": "b"},
      {"expect": "call", "phone": "b", "state": "ended", "end": ["local_declined"]},
      {"expect": "call", "phone": "a", "state": "ended", "end": \(endOfA), "within_ms": 3000}
    ]}
    """
}

@MainActor @Suite(.serialized) struct ConformanceTests {
    // MARK: Every scenario of conformance/scenarios/, then of conformance/bridge/, then of conformance/messages/

    @Test(.enabled(if: hasServerInputs, serverNote))
    func everyScenarioPlaysAgainstTheServerOfTheRun() async throws {
        guard case .server(let server) = environment else {
            if case .invalid(let why) = environment { Issue.record("\(why)") }
            return
        }
        var files: [URL] = []
        for directory in ["scenarios", "bridge", "messages"] {
            files += try FileManager.default.contentsOfDirectory(
                at: conformanceDirectory().appendingPathComponent(directory, isDirectory: true),
                includingPropertiesForKeys: nil
            )
            .filter { $0.pathExtension == "json" }.sorted { $0.lastPathComponent < $1.lastPathComponent }
        }
        #expect(!files.isEmpty, "no scenario file found")
        var outcomes: [Outcome] = []
        var pass = 0
        var skip = 0
        var failed = 0
        for file in files {
            let name = file.deletingPathExtension().lastPathComponent
            let outcome: Outcome
            do {
                outcome = await ScenarioRunner.run(try String(contentsOf: file, encoding: .utf8), server: server)
            } catch {
                outcome = .fail("\(error)")
            }
            outcomes.append(outcome)
            switch outcome {
            case .pass:
                pass += 1
                print("CONFORMANCE \(name) PASS")
            case .skip(let why):
                skip += 1
                print("CONFORMANCE \(name) SKIP \(why)")
            case .fail(let why):
                failed += 1
                print("CONFORMANCE \(name) FAIL \(why)")
            }
        }
        print("CONFORMANCE TOTAL pass=\(pass) skip=\(skip) fail=\(failed)")
        #expect(failed == 0, "\(failed) scenarios failed")
        #expect(ScenarioRunner.isGood(outcomes), "a run that passes nothing proves nothing")
        // Every scenario of the three directories ran (as the stage scripts' CONFORMANCE TOTAL greps want).
        #expect(pass + skip + failed == 17, "\(pass + skip + failed) scenarios ran, not 17")
    }

    @Test func theUserOfASenderIsReadFromAPlainAndAnEncryptedAddress() {
        #expect(userOf("sip:1002@pbx.example") == "1002")
        #expect(userOf("SIP:1002@pbx.example;x=1") == "1002")
        #expect(userOf("1002@pbx.example") == "1002")
        #expect(userOf("1002") == "1002")
        #expect(userOf("sips:4b@host:5061") == "4b")
    }

    // MARK: What `expect media` counts

    private func buffer(_ samples: [Int16]) throws -> AVAudioPCMBuffer {
        let format = try #require(AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 48000, channels: 1, interleaved: true))
        let buffer = try #require(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(samples.count)))
        buffer.frameLength = AVAudioFrameCount(samples.count)
        for (index, sample) in samples.enumerated() { buffer.int16ChannelData![0][index] = sample }
        return buffer
    }

    @Test func anAudioFrameIsADeliveryToTheTapWithANonZeroSample() throws {
        let tally = MediaTally()
        tally.audioArrived(try buffer([0, 0, 0, 0]))
        tally.audioArrived(try buffer([]))
        #expect(tally.audioFrames == 0, "silence is not an audio frame")
        tally.audioArrived(try buffer([0, 0, -3, 0]))
        tally.audioArrived(try buffer([1, 2, 3, 4]))
        #expect(tally.audioFrames == 2)
    }

    @Test func picturesAreCountedPerCall() {
        let tally = MediaTally()
        tally.pictureArrived(call: 1)
        tally.pictureArrived(call: 1)
        tally.pictureArrived(call: 2)
        #expect(tally.pictures(of: 1) == 2 && tally.pictures(of: 2) == 1 && tally.pictures(of: 3) == 0)
    }

    // MARK: The tone judgement

    private func sine(hz: Int, amplitude: Double, rate: Int, milliseconds: Int) -> [Int16] {
        (0..<(rate * milliseconds / 1000)).map {
            Int16((amplitude * sin(2 * Double.pi * Double(hz) * Double($0) / Double(rate))).rounded())
        }
    }

    @Test func theGoertzelPowerOfATonePassesTheThresholdsAtAnyRate() {
        let tone = sine(hz: 600, amplitude: 8000, rate: 48000, milliseconds: 500)
        #expect(Goertzel.power(tone, hz: 600, rate: 48000) > Goertzel.present)
        #expect(Goertzel.power(tone, hz: 800, rate: 48000) < Goertzel.absent)
        #expect(Goertzel.power([Int16](repeating: 0, count: 24000), hz: 600, rate: 48000) < Goertzel.absent)
        #expect(Goertzel.power([], hz: 600, rate: 48000) == 0)
        // The test vector of conformance/README.md: 400 ms at 8 kHz.
        let vector = sine(hz: 600, amplitude: 8000, rate: 8000, milliseconds: 400)
        #expect(abs(Goertzel.power(vector, hz: 600, rate: 8000) - 1.6e7) < 1e6)
        #expect(Goertzel.power(vector, hz: 800, rate: 8000) < 1e5)
        let other = sine(hz: 800, amplitude: 8000, rate: 48000, milliseconds: 500)
        #expect(Goertzel.power(other, hz: 600, rate: 48000) < Goertzel.absent)
    }

    // MARK: The steps of the Bridge, and their bad shapes

    @Test(arguments: [
        (#"{"do": "bridge", "phones": ["a"], "colour": "red"}"#, "colour"),
        (#"{"do": "start", "phone": "e"}"#, "\"e\""),
        (#"{"expect": "tone", "phone": "c", "present": true}"#, "hz"),
        (#"{"expect": "tone", "phone": "c", "hz": 600}"#, "present"),
        (#"{"expect": "tone", "phone": "c", "hz": 600, "present": true, "window_ms": 300}"#, "window_ms"),
        (#"{"expect": "tone", "phone": "c", "hz": 600, "present": true, "window_ms": 6000}"#, "window_ms"),
        (#"{"expect": "tone", "phone": "bridge", "hz": 600, "present": true, "volume": 3}"#, "volume"),
        (#"{"do": "start", "phone": "a", "tone_hz": 0}"#, "tone_hz"),
        (#"{"do": "start", "phone": "a", "tone_hz": 4000}"#, "tone_hz"),
        (#"{"do": "bridge", "phones": ["a"], "tone_hz": 4000}"#, "tone_hz"),
        (#"{"do": "bridge", "phones": "a"}"#, "phones"),
        (#"{"do": "bridge", "phones": ["a", "bridge"]}"#, "bridge"),
        (#"{"do": "merge", "phones": ["a", "e"]}"#, "\"e\""),
        (#"{"do": "merge", "phone": "a"}"#, "phones"),
        (#"{"do": "split", "phone": "a", "phones": ["a"]}"#, "phones"),
        (#"{"expect": "leg", "phone": "a", "mode": "loud"}"#, "loud"),
        (#"{"expect": "leg", "phone": "a"}"#, "mode"),
        (#"{"do": "split", "phone": "a", "error": "exploded"}"#, "exploded"),
    ])
    func aBadShapeOfABridgeStepIsRefusedNamingItsStep(step: String, mentions: String) async {
        let text = #"{"name": "x", "servers": ["testproxy", "pbx"], "steps": [{"do": "wait", "ms": 1}, "# + step + "]}"
        let why = fail(await ScenarioRunner.run(text, server: .unused))
        #expect(
            why?.contains("step 2") == true && why?.contains(mentions) == true,
            "step \(step): reason \(why ?? "no FAIL")")
    }

    // MARK: The message steps, and their bad shapes (the FAIL lines of the reference runner, crates/wisesip-abi/tests/conformance.rs)

    @Test(arguments: [
        (#"{"do": "start", "phone": "a"}, {"do": "send_text", "phone": "a", "to": "c", "text": "hi"}"#, "step 2: phone c has no user"),
        (#"{"expect": "text", "phone": "b", "from": "a", "encrypted": true}"#, "step 1: field \"text\" is missing"),
        (#"{"do": "start", "phone": "a"}, {"do": "send_text", "phone": "a", "text": "hi"}"#, "step 2: field \"to\" is missing"),
        (#"{"expect": "text", "phone": "b", "text": "hi"}"#, "step 1: field \"from\" is missing"),
        (
            #"{"do": "start", "phone": "a"}, {"do": "send_text", "phone": "a", "to": "b", "text": "hi", "colour": "red"}"#,
            "step 2: unknown field \"colour\""
        ),
        (#"{"do": "send_text", "phone": "a", "to": "b", "text": "hi", "encrypted": "yes"}"#, "step 1: field \"encrypted\""),
        (#"{"do": "start", "phone": "a", "e2e": 1}"#, "step 1: field \"e2e\""),
        (#"{"expect": "delivered", "phone": "a", "text": "hi"}"#, "step 1: unknown field \"text\""),
    ])
    func aBadShapeOfAMessageStepIsRefusedAsAFailNamingItsStep(steps: String, wants: String) async {
        let text = #"{"name": "x", "servers": ["testproxy", "pbx"], "steps": ["# + steps + "]}"
        let why = fail(await ScenarioRunner.run(text, server: .unused))
        #expect(why?.contains(wants) == true, "steps \(steps): wanted \(wants), got \(why ?? "no FAIL")")
    }

    @Test func aTextToAPhoneWithNoUserFailsAsASetupBeforeAnythingPlays() async {
        let text = #"{"name": "x", "servers": ["testproxy"], "steps": [{"do": "start", "phone": "a"}, {"do": "send_text", "phone": "a", "to": "d", "text": "hi"}]}"#
        let started = ContinuousClock.now
        let why = fail(await ScenarioRunner.run(text, server: .unused))
        #expect(why?.hasPrefix("setup: step 2") == true && why?.contains("phone d has no user") == true, "reason \(why ?? "no FAIL")")
        #expect(ContinuousClock.now - started < .milliseconds(500), "something was played")
    }

    @Test(.enabled(if: hasServerInputs, serverNote))
    func aTextThatNeverArrivesAndADeliveryOfAPlainTextFailAtTheirSteps() async throws {
        guard case .server(let server) = environment else { return }
        let start = #"{"do": "start", "phone": "a"}, {"do": "start", "phone": "b"}, "#
            + #"{"expect": "registration", "phone": "a", "state": "registered"}, {"expect": "registration", "phone": "b", "state": "registered"}, "#
        let rows = [
            // The text arrived plain; the step wants it encrypted, so it is not met.
            (
                #"{"do": "send_text", "phone": "a", "to": "b", "text": "one"}, {"expect": "text", "phone": "b", "from": "a", "text": "one", "encrypted": true, "within_ms": 500}"#,
                "step 6", "texts so far"
            ),
            // Another text than the one sent.
            (
                #"{"do": "send_text", "phone": "a", "to": "b", "text": "one"}, {"expect": "text", "phone": "b", "from": "a", "text": "two", "within_ms": 500}"#,
                "step 6", "texts so far"
            ),
            // The text sent, but from another phone than the one sent it.
            (
                #"{"do": "send_text", "phone": "a", "to": "b", "text": "one"}, {"expect": "text", "phone": "b", "from": "b", "text": "one", "within_ms": 500}"#,
                "step 6", "texts so far"
            ),
            // A plain text is never delivered in the end-to-end sense, and none sent is none to deliver.
            (
                #"{"do": "send_text", "phone": "a", "to": "b", "text": "one"}, {"expect": "delivered", "phone": "a", "within_ms": 500}"#,
                "step 6", "no encrypted text"
            ),
            (#"{"expect": "delivered", "phone": "a", "within_ms": 500}"#, "step 5", "no encrypted text"),
            // An encrypted text on phones that started without a key is refused by the phone.
            (#"{"do": "send_text", "phone": "a", "to": "b", "text": "one", "encrypted": true}"#, "step 5", "wrong_state"),
        ]
        for (steps, number, mentions) in rows {
            let text = #"{"name": "x", "servers": ["testproxy", "pbx"], "steps": ["# + start + steps + "]}"
            let why = fail(await ScenarioRunner.run(text, server: server))
            #expect(
                why?.contains(number) == true && why?.contains(mentions) == true,
                "steps \(steps): reason \(why ?? "no FAIL")")
        }
    }

    @Test func aBridgeAfterTheStartOfItsPhoneOrASecondBridgeIsRefused() async {
        let late = #"{"name": "x", "servers": ["testproxy"], "steps": [{"do": "start", "phone": "a"}, {"do": "bridge", "phones": ["a", "b"]}]}"#
        let why = fail(await ScenarioRunner.run(late, server: .unused))
        #expect(why?.contains("step 2") == true && why?.contains("bridge") == true, "reason \(why ?? "no FAIL")")
        let twice = #"{"name": "x", "servers": ["testproxy"], "steps": [{"do": "bridge", "phones": ["a"]}, {"do": "bridge", "phones": ["b"]}]}"#
        let second = fail(await ScenarioRunner.run(twice, server: .unused))
        #expect(second?.contains("step 2") == true && second?.contains("second") == true, "reason \(second ?? "no FAIL")")
    }

    @Test(arguments: [
        #"{"do": "start", "phone": "c"}"#,
        #"{"do": "bridge", "phones": ["a", "d"]}"#,
        #"{"do": "dial", "phone": "a", "to": "c"}"#,
        #"{"expect": "tone", "phone": "d", "hz": 600, "present": true}"#,
    ])
    func aPhoneWithNoUserIsASetupFailureBeforeAnythingPlays(step: String) async {
        let text = #"{"name": "x", "servers": ["testproxy", "pbx"], "steps": [{"do": "wait", "ms": 1}, "# + step + "]}"
        let started = ContinuousClock.now
        let why = fail(await ScenarioRunner.run(text, server: .unused))
        #expect(
            why?.hasPrefix("setup: step 2") == true && why?.contains("no user") == true,
            "step \(step): reason \(why ?? "no FAIL")")
        #expect(ContinuousClock.now - started < .milliseconds(500), "something was played")
    }

    @Test(arguments: [
        "2001:x", "2001:x,2002:x,2003:x,2004:x,2005:x", "2001:x,2002", "2001:x,,2002:x", "2001:x,:x",
    ])
    func aUserListOfNoTwoToFourPairsFailsTheRun(users: String) {
        let loaded = ConformanceEnvironment.load([
            "WISESIP_TEST_SERVER": "127.0.0.1:5070", "WISESIP_TEST_SERVER_KIND": "pbx", "WISESIP_TEST_USERS": users,
        ])
        guard case .invalid(let why) = loaded else {
            Issue.record("users \(users) were accepted: \(loaded)")
            return
        }
        #expect(why.contains("WISESIP_TEST_USERS"), "reason \(why)")
    }

    @Test func fourUsersAreTakenInTheOrderOfThePhones() {
        guard
            case .server(let server) = ConformanceEnvironment.load([
                "WISESIP_TEST_SERVER": "127.0.0.1:5070", "WISESIP_TEST_SERVER_KIND": "pbx",
                "WISESIP_TEST_USERS": "1111:p1,1112:p2,1113:p3,1114:p4",
            ])
        else {
            Issue.record("four users were refused")
            return
        }
        #expect(server.users.map(\.name) == ["1111", "1112", "1113", "1114"])
        #expect(server.users.map(\.password) == ["p1", "p2", "p3", "p4"])
    }

    // MARK: The inputs and the verdict of a run

    @Test func aServerKindThatIsNeitherTestproxyNorPbxFailsTheRunBeforeAnythingPlays() {
        let loaded = ConformanceEnvironment.load([
            "WISESIP_TEST_SERVER": "127.0.0.1:5070", "WISESIP_TEST_SERVER_KIND": "asterisk",
            "WISESIP_TEST_USERS": "1021:a,1023:b",
        ])
        guard case .invalid(let why) = loaded else {
            Issue.record("kind asterisk was accepted: \(loaded)")
            return
        }
        #expect(why.contains("asterisk"))
        guard
            case .server(let server) = ConformanceEnvironment.load([
                "WISESIP_TEST_SERVER": "127.0.0.1:5070", "WISESIP_TEST_SERVER_KIND": "pbx",
                "WISESIP_TEST_USERS": "1021:test1021,1023:test1023",
            ])
        else {
            Issue.record("kind pbx with two users was refused")
            return
        }
        #expect(server.kind == "pbx" && server.port == 5070 && server.users.map(\.name) == ["1021", "1023"])
        #expect(server.users.map(\.password) == ["test1021", "test1023"])
    }

    @Test func aRunThatPassesNothingIsNotGood() {
        #expect(!ScenarioRunner.isGood([.skip("x"), .skip("y")]))
        #expect(!ScenarioRunner.isGood([]))
        #expect(!ScenarioRunner.isGood([.pass, .fail("x")]))
        #expect(ScenarioRunner.isGood([.pass, .skip("x")]))
    }

    // MARK: The format

    @Test func aScenarioWithAnUnknownDoFailsNamingItAndItsStep() async {
        let text = """
            {"name": "x", "servers": ["testproxy", "pbx"], "steps": [
              {"do": "start", "phone": "a"}, {"do": "teleport", "phone": "a"}]}
            """
        let why = fail(await ScenarioRunner.run(text, server: .unused))
        #expect(why?.contains("step 2") == true && why?.contains("teleport") == true, "reason: \(why ?? "no FAIL")")
    }

    @Test func anExpectThatCannotComeTrueFailsWithItsStepWithinOneSecond() async {
        let text = """
            {"name": "x", "servers": ["testproxy", "pbx"], "steps": [
              {"do": "wait", "ms": 10},
              {"expect": "call", "phone": "a", "state": "incoming", "within_ms": 300}]}
            """
        let started = ContinuousClock.now
        let outcome = await ScenarioRunner.run(text, server: .unused)
        let elapsed = ContinuousClock.now - started
        let why = fail(outcome)
        #expect(why?.contains("step 2") == true, "reason: \(why ?? "no FAIL")")
        #expect(elapsed < .seconds(1), "took \(elapsed)")
        #expect(elapsed >= .milliseconds(290), "gave up after \(elapsed), before within_ms")
    }

    @Test func anEndObjectTakesTheListOfTheServerKindOfTheRun() throws {
        let scenario = try Scenario.parse(declineScenario(endOfA: #"{"testproxy": ["declined"], "pbx": ["rejected"]}"#))
        let spec = try #require(scenario.endSpecs.last)
        #expect(spec.accepts(.declined, kind: "testproxy"))
        #expect(!spec.accepts(.rejected, kind: "testproxy"))
        #expect(spec.accepts(.rejected, kind: "pbx"))
        #expect(!spec.accepts(.declined, kind: "pbx"))
        #expect(spec.list(for: "testproxy") == [.declined] && spec.list(for: "pbx") == [.rejected])
        let plain = try Scenario.parse(declineScenario(endOfA: #"["declined", "busy"]"#))
        let list = try #require(plain.endSpecs.last)
        #expect(list.accepts(.busy, kind: "pbx") && list.accepts(.declined, kind: "testproxy"))
        #expect(!list.accepts(.rejected, kind: "testproxy"))
    }

    @Test(arguments: [
        (#"{"testproxy": ["declined"]}"#, #"["testproxy", "pbx"]"#, "pbx"),
        (#"{}"#, #"["testproxy"]"#, "testproxy"),
        (#"{"pbx": ["rejected"]}"#, #"["testproxy"]"#, "testproxy"),
        (#"{"testproxy": ["declined"], "pbx": ["rejected"], "asterisk": ["busy"]}"#, #"["testproxy", "pbx"]"#, "asterisk"),
        (#"{"testproxy": ["declined"], "pbx": ["rejected"], "pbx": ["busy"]}"#, #"["testproxy", "pbx"]"#, "twice"),
        (#"{"testproxy": "declined", "pbx": ["rejected"]}"#, #"["testproxy", "pbx"]"#, "list"),
        (#"{"testproxy": ["declined"], "pbx": ["exploded"]}"#, #"["testproxy", "pbx"]"#, "exploded"),
        (#""declined""#, #"["testproxy", "pbx"]"#, "end"),
        (#"{"pbx": ["rejected"], "kind": ["busy"]}"#, #"["pbx"]"#, "kind"),
    ])
    func aMalformedEndIsRefusedWithItsStepAsEveryServerKind(end: String, servers: String, mentions: String) async {
        for kind in ["testproxy", "pbx"] {
            let server = ConformanceServer(host: "127.0.0.1", port: 9, kind: kind, users: [("a", "x"), ("b", "x")])
            let why = fail(await ScenarioRunner.run(declineScenario(endOfA: end, servers: servers), server: server))
            #expect(
                why?.contains("step 9") == true && why?.contains(mentions) == true,
                "kind \(kind), end \(end): reason \(why ?? "no FAIL")")
        }
    }

    @Test func anEndObjectThatHasAListForEveryKindOfTheScenarioIsNotRefused() async {
        let text = declineScenario(endOfA: #"{"pbx": ["rejected"]}"#, servers: #"["pbx"]"#)
        let outcome = await ScenarioRunner.run(text, server: .unused)
        #expect(skipped(outcome), "on testproxy a pbx-only scenario is skipped: \(outcome)")
    }

    // MARK: Against the server of the run

    @Test(.enabled(if: hasServerInputs, serverNote))
    func theListOfTheRunsKindDecidesALiveCall() async throws {
        guard case .server(let server) = environment else { return }
        let right = server.kind == "testproxy" ? "declined" : "rejected"
        let wrong = server.kind == "testproxy" ? "rejected" : "declined"
        let other = server.kind == "testproxy" ? "pbx" : "testproxy"
        let ownKindWrong = #"{"\#(server.kind)": ["\#(wrong)"], "\#(other)": ["\#(right)"]}"#
        let ownKindRight = #"{"\#(server.kind)": ["\#(right)"], "\#(other)": ["\#(wrong)"]}"#
        let refused = fail(await ScenarioRunner.run(declineScenario(endOfA: ownKindWrong), server: server))
        #expect(refused?.contains("step 9") == true && refused?.contains(right) == true, "reason: \(refused ?? "no FAIL")")
        let outcome = await ScenarioRunner.run(declineScenario(endOfA: ownKindRight), server: server)
        #expect(passed(outcome), "\(outcome)")
    }

    /// Scenario 14 up to the two calls, then `rest`.
    private func twoCalls(then rest: String) -> String {
        """
        {"name": "bridge", "servers": ["testproxy", "pbx"], "steps": [
          {"do": "bridge", "phones": ["a", "b"], "tone_hz": 1000},
          {"do": "start", "phone": "a"}, {"do": "start", "phone": "b"},
          {"do": "start", "phone": "c", "tone_hz": 600}, {"do": "start", "phone": "d", "tone_hz": 800},
          {"expect": "registration", "phone": "a", "state": "registered"},
          {"expect": "registration", "phone": "b", "state": "registered"},
          {"expect": "registration", "phone": "c", "state": "registered"},
          {"expect": "registration", "phone": "d", "state": "registered"},
          {"do": "dial", "phone": "c", "to": "a"},
          {"expect": "call", "phone": "a", "state": "incoming"}, {"do": "answer", "phone": "a"},
          {"expect": "call", "phone": "c", "state": "active"},
          {"do": "dial", "phone": "d", "to": "b"},
          {"expect": "call", "phone": "b", "state": "incoming"}, {"do": "answer", "phone": "b"},
          {"expect": "call", "phone": "d", "state": "active"},
          {"expect": "leg", "phone": "a", "mode": "held"}, {"expect": "leg", "phone": "b", "mode": "private"},
          \(rest)
        ]}
        """
    }

    @Test(.enabled(if: hasServerInputs, serverNote))
    func aToneALegAndABridgeCommandThatDoNotHoldFailAtTheirSteps() async throws {
        guard case .server(let server) = environment, server.users.count >= 4 else { return }
        let steps = [
            (#"{"expect": "tone", "phone": "c", "hz": 700, "present": true, "within_ms": 1200}"#, "step 20", "power at 700"),
            (#"{"expect": "tone", "phone": "d", "hz": 1000, "present": false, "within_ms": 1200}"#, "step 20", "power at 1000"),
            (#"{"expect": "tone", "phone": "bridge", "hz": 600, "present": true, "within_ms": 1200}"#, "step 20", "power at 600"),
            (#"{"expect": "leg", "phone": "a", "mode": "merged", "within_ms": 500}"#, "step 20", "newest mode is held"),
            (#"{"do": "split", "phone": "a"}"#, "step 20", "not_merged"),
            (#"{"do": "merge", "phones": ["a", "c"]}"#, "step 20", "invalid_argument"),
            (#"{"do": "merge", "phones": ["a", "b"], "error": "wrong_state"}"#, "step 20", "wrong_state"),
        ]
        for (step, number, mentions) in steps {
            let why = fail(await ScenarioRunner.run(twoCalls(then: step), server: server))
            #expect(
                why?.contains(number) == true && why?.contains(mentions) == true,
                "step \(step): reason \(why ?? "no FAIL")")
        }
        let held = twoCalls(then: #"{"do": "merge", "phones": ["a", "b"]}, {"do": "split", "phone": "a", "error": "not_merged"}"#)
        let after = fail(await ScenarioRunner.run(held, server: server))
        #expect(after?.contains("step 21") == true, "reason \(after ?? "no FAIL")")
    }

    @Test(.enabled(if: hasServerInputs, serverNote))
    func aMediaCountThatTheCallCannotReachFailsAtItsStep() async throws {
        guard case .server(let server) = environment else { return }
        let text = """
            {"name": "media", "servers": ["testproxy", "pbx"], "steps": [
              {"do": "start", "phone": "a"}, {"do": "start", "phone": "b"},
              {"expect": "registration", "phone": "a", "state": "registered"},
              {"expect": "registration", "phone": "b", "state": "registered"},
              {"do": "dial", "phone": "a", "to": "b", "video": false},
              {"expect": "call", "phone": "b", "state": "incoming"},
              {"do": "answer", "phone": "b", "video": false},
              {"expect": "call", "phone": "a", "state": "active"},
              {"expect": "media", "phone": "a", "audio_frames_min": 1000000, "within_ms": 1500}]}
            """
        let why = fail(await ScenarioRunner.run(text, server: server))
        #expect(why?.contains("step 9") == true && why?.contains("audio frames") == true, "reason: \(why ?? "no FAIL")")
    }

    @Test(.enabled(if: hasServerInputs, serverNote))
    func muteAndCameraStepsAreAppliedThroughThePhone() async throws {
        guard case .server(let server) = environment else { return }
        let text = """
            {"name": "mute", "servers": ["testproxy", "pbx"], "steps": [
              {"do": "start", "phone": "a"},
              {"expect": "registration", "phone": "a", "state": "registered"},
              {"do": "mute", "phone": "a", "on": true}, {"do": "camera", "phone": "a", "on": false},
              {"do": "mute", "phone": "a", "on": false}, {"do": "camera", "phone": "a", "on": true}]}
            """
        let outcome = await ScenarioRunner.run(text, server: server)
        #expect(passed(outcome), "\(outcome)")
    }

    @Test(.enabled(if: hasServerInputs, serverNote))
    func aMuteStepOnAPhoneThatWasNotStartedFailsAtItsStep() async throws {
        guard case .server(let server) = environment else { return }
        let text = """
            {"name": "mute", "servers": ["testproxy", "pbx"], "steps": [{"do": "mute", "phone": "a", "on": true}]}
            """
        let why = fail(await ScenarioRunner.run(text, server: server))
        #expect(why?.contains("step 1") == true && why?.contains("not been started") == true, "reason: \(why ?? "no FAIL")")
    }
}
