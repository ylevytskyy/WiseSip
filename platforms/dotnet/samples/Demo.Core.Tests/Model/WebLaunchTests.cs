using Demo.Core.Kit;
using Demo.Core.Model;
using Demo.Core.Tests.Support;
using Xunit;

namespace Demo.Core.Tests.Model;

// New tests: parseWebLaunch has no direct TS test (model/web.ts:34-60); inputs are the addresses of web.test.ts.
public class WebLaunchTests
{
    private static double LocalMs(int y, int mo, int d, int h, int mi, int s) =>
        new DateTimeOffset(new DateTime(y, mo, d, h, mi, s, DateTimeKind.Local)).ToUnixTimeMilliseconds();

    // describe: accounts
    [Fact(DisplayName = "accounts in the address are of the test PBX: synthetic, silent, auto-registered")]
    public void AccountsGetPbxDefaults()
    {
        var w = Web.ParseWebLaunch("?accounts=1001:test1001,1003:test1003");
        Assert.Equal([new LaunchAccount("1001", "test1001"), new LaunchAccount("1003", "test1003")], w.Launch.ExtraAccounts);
        Assert.Equal("127.0.0.1", w.Launch.Server);
        Assert.Equal(5070, w.Launch.Port);
        Assert.True(w.Launch.Synthetic);
        Assert.True(w.Launch.Silent);
        Assert.True(w.Launch.AutoRegister);
    }

    [Fact(DisplayName = "a percent-encoded comma in a password is the password's own")]
    public void EncodedCommaInPassword()
    {
        var w = Web.ParseWebLaunch("?accounts=1001:p%252Cw");
        Assert.Equal([new LaunchAccount("1001", "p,w")], w.Launch.ExtraAccounts);
    }

    // describe: profiles
    [Fact(DisplayName = "profiles are read as label:user:password:on|off and are not PBX")]
    public void Profiles()
    {
        var w = Web.ParseWebLaunch("?profiles=Alice:1171:pw:on,Spare:1173:pw:off");
        Assert.Equal(
            Dump.Of(new[] { new WebProfile("Alice", "1171", "pw", true), new WebProfile("Spare", "1173", "pw", false) }),
            Dump.Of(w.Profiles));
        Assert.True(w.Launch.Synthetic);
        Assert.True(w.Launch.Silent);
        Assert.Null(w.Launch.Server);
        Assert.False(w.Launch.IsEphemeral);
    }

    [Fact(DisplayName = "profiles may be percent-encoded")]
    public void ProfilesEncoded()
    {
        var w = Web.ParseWebLaunch("?profiles=Alice%3A1171%3Apw%3Aon%2CSpare%3A1173%3Apw");
        Assert.Equal(
            Dump.Of(new[] { new WebProfile("Alice", "1171", "pw", true), new WebProfile("Spare", "1173", "pw", false) }),
            Dump.Of(w.Profiles));
    }

    [Fact(DisplayName = "a profile without a user is dropped; a missing password is empty and a missing state is off")]
    public void ProfileDefaults()
    {
        var w = Web.ParseWebLaunch("?profiles=Nobody,Bob:1175,Eve::pw:on");
        Assert.Equal(Dump.Of(new[] { new WebProfile("Bob", "1175", "", false) }), Dump.Of(w.Profiles));
    }

    [Fact(DisplayName = "no profiles leaves Profiles null and the launch flags alone")]
    public void NoProfiles()
    {
        var w = Web.ParseWebLaunch("?profiles=");
        Assert.Null(w.Profiles);
        Assert.False(w.Launch.Synthetic);
    }

    // describe: editor
    [Theory(DisplayName = "editor=1 opens the editor, anything else does not")]
    [InlineData("?editor=1", true)]
    [InlineData("?editor=0", false)]
    [InlineData("?editor=true", false)]
    [InlineData("", false)]
    public void Editor(string search, bool expected) => Assert.Equal(expected, Web.ParseWebLaunch(search).Editor);

    // describe: script
    [Fact(DisplayName = "script is the launch script")]
    public void Script()
    {
        var w = Web.ParseWebLaunch("?script=wait=3,call=1003,hold");
        Assert.Equal(Dump.Of(new ScriptStep[] { new ScriptStep.Wait(3), new ScriptStep.Call("1003", true), new ScriptStep.Hold() }),
            Dump.Of(w.Launch.Script));
    }

    // describe: clock
    [Fact(DisplayName = "clock without an offset is local time")]
    public void ClockLocal()
    {
        Assert.Equal(LocalMs(2026, 1, 1, 7, 5, 13), Web.ParseWebLaunch("?clock=2026-01-01T07:05:13").ClockStart);
        Assert.Equal(LocalMs(2026, 1, 1, 7, 5, 0), Web.ParseWebLaunch("?clock=2026-01-01T07:05").ClockStart);
    }

    [Fact(DisplayName = "clock keeps the milliseconds")]
    public void ClockMilliseconds()
    {
        Assert.Equal(LocalMs(2026, 1, 1, 7, 5, 13) + 250, Web.ParseWebLaunch("?clock=2026-01-01T07:05:13.250").ClockStart);
    }

    [Fact(DisplayName = "clock with Z or an offset is that offset; a date alone is UTC midnight")]
    public void ClockOffsets()
    {
        Assert.Equal(1767251113000d, Web.ParseWebLaunch("?clock=2026-01-01T07:05:13Z").ClockStart);
        Assert.Equal(1767251113000d - 2 * 3600_000, Web.ParseWebLaunch("?clock=2026-01-01T07:05:13%2B02:00").ClockStart);
        Assert.Equal(1767225600000d, Web.ParseWebLaunch("?clock=2026-01-01").ClockStart);
    }

    [Theory(DisplayName = "clock that is not ISO-8601 is ignored")]
    [InlineData("?clock=garbage")]
    [InlineData("?clock=")]
    [InlineData("?clock=2026-13-01")]
    [InlineData("?clock=2026-01-01T25:00:00")]
    [InlineData("")]
    public void ClockInvalid(string search) => Assert.Null(Web.ParseWebLaunch(search).ClockStart);

    // describe: preview
    [Theory(DisplayName = "preview accepts the integers 2 to 4 only")]
    [InlineData("?preview=2", 2)]
    [InlineData("?preview=3", 3)]
    [InlineData("?preview=4", 4)]
    [InlineData("?preview=1", null)]
    [InlineData("?preview=5", null)]
    [InlineData("?preview=", null)]
    [InlineData("?preview=abc", null)]
    [InlineData("?preview=2.5", null)]
    [InlineData("?preview=0x3", 3)]
    [InlineData("?preview=%203%20", 3)]
    [InlineData("", null)]
    public void Preview(string search, int? expected) => Assert.Equal(expected, Web.ParseWebLaunch(search).Preview);

    // describe: incoming
    [Fact(DisplayName = "incoming=user:seconds is the far end that calls after that many seconds")]
    public void Incoming()
    {
        Assert.Equal(new WebIncoming("1003", 6), Web.ParseWebLaunch("?incoming=1003:6").Incoming);
        Assert.Equal(new WebIncoming("1003", 1.5), Web.ParseWebLaunch("?incoming=1003:1.5").Incoming);
    }

    [Theory(DisplayName = "incoming without a user or without seconds is ignored")]
    [InlineData("?incoming=1003")]
    [InlineData("?incoming=:6")]
    [InlineData("?incoming=1003:")]
    [InlineData("?incoming=1003:x")]
    [InlineData("?incoming=1003:Infinity")]
    [InlineData("")]
    public void IncomingIgnored(string search) => Assert.Null(Web.ParseWebLaunch(search).Incoming);

    [Fact(DisplayName = "without keys everything is open")]
    public void Defaults()
    {
        var w = Web.ParseWebLaunch("");
        Assert.Empty(w.Launch.ExtraAccounts);
        Assert.Null(w.Launch.Server);
        Assert.Null(w.ClockStart);
        Assert.Null(w.Preview);
        Assert.Null(w.Profiles);
        Assert.False(w.Editor);
        Assert.Null(w.Incoming);
    }
}
