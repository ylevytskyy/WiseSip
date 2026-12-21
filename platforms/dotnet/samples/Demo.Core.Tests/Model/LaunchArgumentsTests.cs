using Demo.Core.Design;
using Demo.Core.Kit;
using Demo.Core.L10n;
using Demo.Core.Model;
using Demo.Core.Tests.Support;
using Demo.Core.View;
using Xunit;

namespace Demo.Core.Tests.Model;

// New tests: LaunchArguments has no TS counterpart (decided design: key=value or --key=value tokens read as an address query).
public class LaunchArgumentsTests
{
    [Fact(DisplayName = "ToSearch strips one leading -- from each token and joins them as a query")]
    public void ToSearch()
    {
        Assert.Equal("?accounts=1001:pw&script=wait=3&theme=dark", LaunchArguments.ToSearch(["--accounts=1001:pw", "script=wait=3", "--theme=dark"]));
        Assert.Equal("?", LaunchArguments.ToSearch([]));
        Assert.Equal("?--x=1", LaunchArguments.ToSearch(["----x=1"]));
    }

    [Fact(DisplayName = "accounts= gives the extra accounts of the test PBX")]
    public void Accounts()
    {
        var a = LaunchArguments.Parse(["accounts=1001:test1001,1003:test1003"]);
        Assert.Equal([new LaunchAccount("1001", "test1001"), new LaunchAccount("1003", "test1003")], a.Web.Launch.ExtraAccounts);
        Assert.Equal("127.0.0.1", a.Web.Launch.Server);
        Assert.Equal(5070, a.Web.Launch.Port);
        Assert.True(a.Web.Launch.Synthetic);
        Assert.True(a.Web.Launch.Silent);
        Assert.True(a.Web.Launch.AutoRegister);
    }

    [Fact(DisplayName = "a password with an encoded comma is written %252C and read as the comma")]
    public void EncodedComma()
    {
        var a = LaunchArguments.Parse(["--accounts=1001:p%252Cw"]);
        Assert.Equal([new LaunchAccount("1001", "p,w")], a.Web.Launch.ExtraAccounts);
    }

    [Fact(DisplayName = "a literal ampersand in a value is written %26")]
    public void EncodedAmpersand()
    {
        var a = LaunchArguments.Parse(["--script=digits=1%262"]);
        Assert.Equal(Dump.Of(new ScriptStep[] { new ScriptStep.Digits("1&2") }), Dump.Of(a.Web.Launch.Script));
    }

    [Fact(DisplayName = "profiles= gives saved profiles, synthetic and silent, not PBX")]
    public void Profiles()
    {
        var a = LaunchArguments.Parse(["profiles=Alice:1171:pw:on,Spare:1173:pw:off"]);
        Assert.Equal(Dump.Of(new[] { new WebProfile("Alice", "1171", "pw", true), new WebProfile("Spare", "1173", "pw", false) }), Dump.Of(a.Web.Profiles));
        Assert.True(a.Web.Launch.Synthetic);
        Assert.True(a.Web.Launch.Silent);
        Assert.Null(a.Web.Launch.Server);
        Assert.False(a.Web.Launch.IsEphemeral);
    }

    [Fact(DisplayName = "editor=1 opens the account editor")]
    public void Editor()
    {
        Assert.True(LaunchArguments.Parse(["editor=1"]).Web.Editor);
        Assert.False(LaunchArguments.Parse(["editor=0"]).Web.Editor);
        Assert.False(LaunchArguments.Parse([]).Web.Editor);
    }

    [Fact(DisplayName = "script= gives the launch script")]
    public void Script()
    {
        var a = LaunchArguments.Parse(["script=wait=3,call=1003,hold"]);
        Assert.Equal(Dump.Of(new ScriptStep[] { new ScriptStep.Wait(3), new ScriptStep.Call("1003", true), new ScriptStep.Hold() }), Dump.Of(a.Web.Launch.Script));
    }

    [Fact(DisplayName = "clock= is a frozen clock start in local time; garbage is ignored")]
    public void Clock()
    {
        var local = new DateTimeOffset(new DateTime(2026, 1, 1, 7, 5, 13, DateTimeKind.Local)).ToUnixTimeMilliseconds();
        Assert.Equal(local, LaunchArguments.Parse(["clock=2026-01-01T07:05:13"]).Web.ClockStart);
        Assert.Null(LaunchArguments.Parse(["clock=garbage"]).Web.ClockStart);
    }

    [Fact(DisplayName = "theme=, lang= and capture= give the query")]
    public void QueryKeys()
    {
        Assert.Equal(new Query(ThemeMode.Light, Language.Pl, true), LaunchArguments.Parse(["theme=light", "lang=pl", "capture=flat"]).Query);
        Assert.Equal(new Query(null, null, false), LaunchArguments.Parse(["theme=x", "lang=de", "capture=glass"]).Query);
    }

    [Theory(DisplayName = "preview= accepts 2, 3 and 4 only")]
    [InlineData("preview=2", 2)]
    [InlineData("preview=3", 3)]
    [InlineData("--preview=4", 4)]
    [InlineData("preview=1", null)]
    [InlineData("preview=5", null)]
    [InlineData("preview=", null)]
    [InlineData("preview=abc", null)]
    public void Preview(string token, int? expected) => Assert.Equal(expected, LaunchArguments.Parse([token]).Web.Preview);

    [Fact(DisplayName = "incoming= is the far end and the seconds; without either it is ignored")]
    public void Incoming()
    {
        Assert.Equal(new WebIncoming("1003", 6), LaunchArguments.Parse(["incoming=1003:6"]).Web.Incoming);
        Assert.Null(LaunchArguments.Parse(["incoming=1003"]).Web.Incoming);
        Assert.Null(LaunchArguments.Parse(["incoming=:6"]).Web.Incoming);
    }

    [Fact(DisplayName = "without arguments everything is open")]
    public void NoArguments()
    {
        var a = LaunchArguments.Parse([]);
        Assert.Empty(a.Web.Launch.ExtraAccounts);
        Assert.Null(a.Web.Launch.Server);
        Assert.Null(a.Web.ClockStart);
        Assert.Null(a.Web.Preview);
        Assert.Null(a.Web.Profiles);
        Assert.False(a.Web.Editor);
        Assert.Null(a.Web.Incoming);
        Assert.Equal(new Query(null, null, false), a.Query);
    }

    [Fact(DisplayName = "unknown tokens and Swift-style flags are ignored, and the first value of a duplicate key wins")]
    public void UnknownAndDuplicates()
    {
        var a = LaunchArguments.Parse(["--user", "1001", "--auto-register", "nonsense", "theme=dark", "theme=light", "foo=bar"]);
        Assert.Null(a.Web.Launch.User);
        Assert.False(a.Web.Launch.AutoRegister);
        Assert.Equal(ThemeMode.Dark, a.Query.Theme);
    }
}
