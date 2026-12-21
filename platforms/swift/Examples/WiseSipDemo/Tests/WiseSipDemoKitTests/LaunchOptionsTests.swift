import Testing
@testable import WiseSipDemoKit

@Suite struct LaunchOptionsTests {
    @Test func emptyIsDefaults() {
        #expect(LaunchOptions.parse([]) == LaunchOptions())
    }

    @Test func parsesEveryOption() {
        let o = LaunchOptions.parse([
            "--user", "1001", "--password", "pw", "--server", "10.0.0.1", "--port", "5070",
            "--transport", "tcp", "--synthetic", "--silent", "--auto-register", "--auto-answer",
            "--auto-call", "1002", "--log", "/tmp/a.log", "--snapshot", "/tmp/a.png",
            "--window-x", "40", "--window-y", "80.5",
        ])
        #expect(o.user == "1001")
        #expect(o.password == "pw")
        #expect(o.server == "10.0.0.1")
        #expect(o.port == 5070)
        #expect(o.tcp == true)
        #expect(o.synthetic && o.silent && o.autoRegister && o.autoAnswer)
        #expect(o.autoCall == "1002")
        #expect(o.logFile == "/tmp/a.log")
        #expect(o.snapshotFile == "/tmp/a.png")
        #expect(o.windowX == 40)
        #expect(o.windowY == 80.5)
    }

    @Test func transportIsCaseInsensitiveAndUdpIsFalse() {
        #expect(LaunchOptions.parse(["--transport", "UDP"]).tcp == false)
        #expect(LaunchOptions.parse(["--transport", "TCP"]).tcp == true)
        #expect(LaunchOptions.parse(["--transport", "sctp"]).tcp == nil)
    }

    @Test func badAndUnknownArgumentsAreIgnored() {
        let o = LaunchOptions.parse(["-NSDocumentRevisionsDebugMode", "YES", "--port", "abc", "--window-x", "x", "--user"])
        #expect(o == LaunchOptions())
        #expect(LaunchOptions.parse(["--port", "70000"]).port == nil)
    }

    @Test func aScriptIsStepsInOrder() {
        let o = LaunchOptions.parse(["--script", "wait=2.5,call=1003,call-audio=sip:a@b,answer,answer-audio,decline,hold,resume,mute,unmute,camera-off,camera-on,digits=12#,hang-up"])
        #expect(o.script == [
            .wait(2.5), .call("1003", video: true), .call("sip:a@b", video: false), .answer(video: true),
            .answer(video: false), .decline, .hold, .resume, .mute(true), .mute(false), .camera(false),
            .camera(true), .digits("12#"), .hangUp,
        ])
    }

    @Test func stepsThatAreNotUnderstoodAreLeftOut() {
        #expect(LaunchOptions.parse(["--script", "dance,wait=x,wait=-1,wait=inf,wait=nan,wait=1e999,call=,hold"]).script == [.hold])
        #expect(LaunchOptions.parse(["--script"]).script.isEmpty)
    }

    @Test func cliAccountsAndEphemeral() {
        let o = LaunchOptions.parse(["--user", "1001", "--password", "x"])
        #expect(o.cliAccounts == [LaunchAccount(user: "1001", password: "x")])
        #expect(o.isEphemeral)
        #expect(!LaunchOptions.parse([]).isEphemeral)
        #expect(LaunchOptions.parse([]).cliAccounts.isEmpty)
        for flags in [["--password", "x"], ["--server", "s"], ["--port", "5060"], ["--transport", "tcp"]] {
            #expect(LaunchOptions.parse(flags).isEphemeral)
        }
    }

    @Test func extraAccountsAreRepeatableAndSplitAtFirstColon() {
        let alone = LaunchOptions.parse(["--account", "1172:test1172"])
        #expect(alone.isEphemeral)
        #expect(alone.extraAccounts == [LaunchAccount(user: "1172", password: "test1172")])
        let both = LaunchOptions.parse(["--account", "1172:a:b", "--user", "1001", "--password", "x", "--account", "1171:p", "--window-png", "/tmp/w.png"])
        #expect(both.cliAccounts == [
            LaunchAccount(user: "1001", password: "x"),
            LaunchAccount(user: "1172", password: "a:b"),
            LaunchAccount(user: "1171", password: "p"),
        ])
        #expect(both.windowPNG == "/tmp/w.png")
        for bad in ["1172", ":pw", "1172:", ":"] {
            let o = LaunchOptions.parse(["--account", bad])
            #expect(o.extraAccounts.isEmpty && !o.isEphemeral)
        }
    }

    @Test func accountScriptSteps() {
        let o = LaunchOptions.parse(["--script", "call-from=1171:1173,call-audio-from=1172:1174,answer=1171,hold=1171,resume=1171,hang-up=1172,merge,split=1171,wait-calls=2,screenshot,answer"])
        #expect(o.script == [
            .callFrom(user: "1171", target: "1173", video: true),
            .callFrom(user: "1172", target: "1174", video: false),
            .answerAccount("1171"), .holdAccount("1171"), .resumeAccount("1171"), .hangUpAccount("1172"),
            .merge, .split("1171"), .waitCalls(2), .screenshot, .answer(video: true),
        ])
    }

    @Test func malformedAccountStepsAreLeftOut() {
        let bad = "call-from=1171,call-from=:1173,call-from=1171:,split,wait-calls=0,wait-calls=9,wait-calls=x,wait-calls,merge=1,screenshot=1"
        #expect(LaunchOptions.parse(["--script", bad]).script.isEmpty)
        #expect(LaunchOptions.parse(["--script", "wait-calls=1,wait-calls=8"]).script == [.waitCalls(1), .waitCalls(8)])
    }
}
