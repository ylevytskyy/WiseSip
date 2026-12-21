using Demo.Core.Kit;
using Demo.Core.Tests.Support;
using Xunit;

namespace Demo.Core.Tests.Kit;

public class LaunchTests
{
    private static LaunchOptions Parse(params string[] args) => Launch.ParseLaunchArgs(args);

    // describe: LaunchOptions
    [Fact(DisplayName = "emptyIsDefaults")]
    public void EmptyIsDefaults()
    {
        Assert.Equal(Dump.Of(Launch.DefaultLaunchOptions()), Dump.Of(Parse()));
    }

    [Fact(DisplayName = "parsesEveryOption")]
    public void ParsesEveryOption()
    {
        var o = Parse(
            "--user", "1001", "--password", "pw", "--server", "10.0.0.1", "--port", "5070",
            "--transport", "tcp", "--synthetic", "--silent", "--auto-register", "--auto-answer",
            "--auto-call", "1002", "--log", "/tmp/a.log", "--snapshot", "/tmp/a.png",
            "--window-x", "40", "--window-y", "80.5");
        Assert.Equal("1001", o.User);
        Assert.Equal("pw", o.Password);
        Assert.Equal("10.0.0.1", o.Server);
        Assert.Equal(5070, o.Port);
        Assert.True(o.Tcp);
        Assert.True(o.Synthetic && o.Silent && o.AutoRegister && o.AutoAnswer);
        Assert.Equal("1002", o.AutoCall);
        Assert.Equal("/tmp/a.log", o.LogFile);
        Assert.Equal("/tmp/a.png", o.SnapshotFile);
        Assert.Equal(40d, o.WindowX);
        Assert.Equal(80.5, o.WindowY);
    }

    [Fact(DisplayName = "transportIsCaseInsensitiveAndUdpIsFalse")]
    public void TransportIsCaseInsensitiveAndUdpIsFalse()
    {
        Assert.False(Parse("--transport", "UDP").Tcp);
        Assert.True(Parse("--transport", "TCP").Tcp);
        Assert.Null(Parse("--transport", "sctp").Tcp);
    }

    [Fact(DisplayName = "badAndUnknownArgumentsAreIgnored")]
    public void BadAndUnknownArgumentsAreIgnored()
    {
        var o = Parse("-NSDocumentRevisionsDebugMode", "YES", "--port", "abc", "--window-x", "x", "--user");
        Assert.Equal(Dump.Of(Launch.DefaultLaunchOptions()), Dump.Of(o));
        Assert.Null(Parse("--port", "70000").Port);
    }

    [Fact(DisplayName = "aScriptIsStepsInOrder")]
    public void AScriptIsStepsInOrder()
    {
        var o = Parse("--script", "wait=2.5,call=1003,call-audio=sip:a@b,answer,answer-audio,decline,hold,resume,mute,unmute,camera-off,camera-on,digits=12#,hang-up");
        var expected = new List<ScriptStep>
        {
            new ScriptStep.Wait(2.5), new ScriptStep.Call("1003", true),
            new ScriptStep.Call("sip:a@b", false), new ScriptStep.Answer(true),
            new ScriptStep.Answer(false), new ScriptStep.Decline(), new ScriptStep.Hold(), new ScriptStep.Resume(),
            new ScriptStep.Mute(true), new ScriptStep.Mute(false), new ScriptStep.Camera(false),
            new ScriptStep.Camera(true), new ScriptStep.Digits("12#"), new ScriptStep.HangUp(),
        };
        Assert.Equal(Dump.Of(expected), Dump.Of(o.Script));
    }

    [Fact(DisplayName = "stepsThatAreNotUnderstoodAreLeftOut")]
    public void StepsThatAreNotUnderstoodAreLeftOut()
    {
        Assert.Equal(Dump.Of(new List<ScriptStep> { new ScriptStep.Hold() }),
            Dump.Of(Parse("--script", "dance,wait=x,wait=-1,wait=inf,wait=nan,wait=1e999,call=,hold").Script));
        Assert.Empty(Parse("--script").Script);
    }

    [Fact(DisplayName = "cliAccountsAndEphemeral")]
    public void CliAccountsAndEphemeral()
    {
        var o = Parse("--user", "1001", "--password", "x");
        Assert.Equal(Dump.Of(new List<LaunchAccount> { new("1001", "x") }), Dump.Of(o.CliAccounts));
        Assert.True(o.IsEphemeral);
        Assert.False(Parse().IsEphemeral);
        Assert.Empty(Parse().CliAccounts);
        foreach (var flags in new[] { new[] { "--password", "x" }, new[] { "--server", "s" }, new[] { "--port", "5060" }, new[] { "--transport", "tcp" } })
        {
            Assert.True(Parse(flags).IsEphemeral, string.Join(" ", flags));
        }
    }

    [Fact(DisplayName = "extraAccountsAreRepeatableAndSplitAtFirstColon")]
    public void ExtraAccountsAreRepeatableAndSplitAtFirstColon()
    {
        var alone = Parse("--account", "1172:test1172");
        Assert.True(alone.IsEphemeral);
        Assert.Equal(Dump.Of(new List<LaunchAccount> { new("1172", "test1172") }), Dump.Of(alone.ExtraAccounts));
        var both = Parse("--account", "1172:a:b", "--user", "1001", "--password", "x", "--account", "1171:p", "--window-png", "/tmp/w.png");
        Assert.Equal(Dump.Of(new List<LaunchAccount> { new("1001", "x"), new("1172", "a:b"), new("1171", "p") }), Dump.Of(both.CliAccounts));
        Assert.Equal("/tmp/w.png", both.WindowPNG);
        foreach (var bad in new[] { "1172", ":pw", "1172:", ":" })
        {
            var o = Parse("--account", bad);
            Assert.True(o.ExtraAccounts.Count == 0 && !o.IsEphemeral, bad);
        }
    }

    [Fact(DisplayName = "accountScriptSteps")]
    public void AccountScriptSteps()
    {
        var o = Parse("--script", "call-from=1171:1173,call-audio-from=1172:1174,answer=1171,hold=1171,resume=1171,hang-up=1172,merge,split=1171,wait-calls=2,screenshot,answer");
        var expected = new List<ScriptStep>
        {
            new ScriptStep.CallFrom("1171", "1173", true),
            new ScriptStep.CallFrom("1172", "1174", false),
            new ScriptStep.AnswerAccount("1171"), new ScriptStep.HoldAccount("1171"),
            new ScriptStep.ResumeAccount("1171"), new ScriptStep.HangUpAccount("1172"),
            new ScriptStep.Merge(), new ScriptStep.Split("1171"), new ScriptStep.WaitCalls(2),
            new ScriptStep.Screenshot(), new ScriptStep.Answer(true),
        };
        Assert.Equal(Dump.Of(expected), Dump.Of(o.Script));
    }

    [Fact(DisplayName = "malformedAccountStepsAreLeftOut")]
    public void MalformedAccountStepsAreLeftOut()
    {
        const string bad = "call-from=1171,call-from=:1173,call-from=1171:,split,wait-calls=0,wait-calls=9,wait-calls=x,wait-calls,merge=1,screenshot=1";
        Assert.Empty(Parse("--script", bad).Script);
        Assert.Equal(Dump.Of(new List<ScriptStep> { new ScriptStep.WaitCalls(1), new ScriptStep.WaitCalls(8) }),
            Dump.Of(Parse("--script", "wait-calls=1,wait-calls=8").Script));
    }

    // describe: launch from a URL query (web)
    [Fact(DisplayName = "script and accounts in the address give the same steps and accounts as the arguments")]
    public void ScriptAndAccountsInTheAddressGiveTheSameStepsAndAccountsAsTheArguments()
    {
        var o = Launch.ParseLaunchQuery("?accounts=1001,1002:pw:x&script=call=1003,wait=4,digits=12%23");
        Assert.Equal(Dump.Of(new List<ScriptStep>
        {
            new ScriptStep.Call("1003", true),
            new ScriptStep.Wait(4),
            new ScriptStep.Digits("12#"),
        }), Dump.Of(o.Script));
        Assert.Equal(Dump.Of(new List<LaunchAccount> { new("1001", ""), new("1002", "pw:x") }), Dump.Of(o.ExtraAccounts));
        Assert.Equal(new[] { "1001", "1002" }, o.CliAccounts.Select(a => a.User).ToArray());
    }

    [Fact(DisplayName = "a percent-encoded comma or colon in a password stays in its account")]
    public void APercentEncodedCommaOrColonInAPasswordStaysInItsAccount()
    {
        var o = Launch.ParseLaunchQuery("?accounts=1001:p%252Cw%253A1,1002:plain");
        Assert.Equal(Dump.Of(new List<LaunchAccount> { new("1001", "p,w:1"), new("1002", "plain") }), Dump.Of(o.ExtraAccounts));
    }

    [Fact(DisplayName = "a query with neither is the defaults, and unknown keys and bad steps are ignored")]
    public void AQueryWithNeitherIsTheDefaultsAndUnknownKeysAndBadStepsAreIgnored()
    {
        var defaults = Dump.Of(Launch.DefaultLaunchOptions());
        Assert.Equal(defaults, Dump.Of(Launch.ParseLaunchQuery("")));
        Assert.Equal(defaults, Dump.Of(Launch.ParseLaunchQuery("?state=one-account&lang=uk")));
        Assert.Equal(Dump.Of(new List<ScriptStep> { new ScriptStep.Hold() }), Dump.Of(Launch.ParseLaunchQuery("?script=dance,hold").Script));
    }

    [Fact(DisplayName = "a full URL and a fragment are accepted; a malformed escape does not throw")]
    public void AFullUrlAndAFragmentAreAcceptedAMalformedEscapeDoesNotThrow()
    {
        Assert.Equal(Dump.Of(new List<ScriptStep> { new ScriptStep.Hold() }),
            Dump.Of(Launch.ParseLaunchQuery("http://localhost:8081/?script=hold#top").Script));
        var ex = Record.Exception(() => Launch.ParseLaunchQuery("?script=%E0%A4%A"));
        Assert.Null(ex);
    }

    [Fact(DisplayName = "shares the step grammar")]
    public void SharesTheStepGrammar()
    {
        Assert.Equal(new ScriptStep.Merge(), Launch.ParseScriptStep("merge"));
        Assert.Null(Launch.ParseScriptStep("merge=1"));
    }
}
