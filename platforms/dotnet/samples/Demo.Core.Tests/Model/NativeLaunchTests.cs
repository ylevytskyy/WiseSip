using Demo.Core.Kit;
using Demo.Core.Model;
using Xunit;

namespace Demo.Core.Tests.Model;

// Port of the "launch of the native app" describe of platforms/expo/wise_sip_demo/src/phone/__tests__/native.test.ts, over command-line tokens.
public class NativeLaunchTests
{
    [Fact(DisplayName = "reads accounts, server, media flags and the script from a deep link")]
    public void ReadsAccountsServerMediaFlagsAndScript()
    {
        var o = NativeLaunch.Parse(["accounts=1001:test1001", "--server=127.0.0.1", "port=5070", "transport=udp", "synthetic=1", "--silent=1", "auto-register=1", "auto-answer=1", "script=wait=1,call=1003"]);
        Assert.Single(o.ExtraAccounts);
        Assert.Equal("1001", o.ExtraAccounts[0].User);
        Assert.True(o.ExtraAccounts[0].Password == "test1001", "password differs");
        Assert.Equal("127.0.0.1", o.Server);
        Assert.Equal(5070, o.Port);
        Assert.False(o.Tcp);
        Assert.True(o.Synthetic && o.Silent && o.AutoRegister && o.AutoAnswer);
        Assert.Equal(2, o.Script.Count);
        Assert.Equal(new ScriptStep.Wait(1), o.Script[0]);
        Assert.Equal(new ScriptStep.Call("1003", true), o.Script[1]);
        Assert.True(o.IsEphemeral);
    }

    [Fact(DisplayName = "reads the same keys from the launch arguments of the app")]
    public void ReadsOtherValues()
    {
        var o = NativeLaunch.Parse(["accounts=1001:pw,1003:pw", "server=10.0.0.5", "port=5060", "transport=TCP", "script=call-audio=1003"]);
        Assert.Equal(["1001", "1003"], o.ExtraAccounts.Select(a => a.User));
        Assert.Equal("10.0.0.5", o.Server);
        Assert.Equal(5060, o.Port);
        Assert.True(o.Tcp);
        Assert.Equal(new ScriptStep.Call("1003", false), Assert.Single(o.Script));
    }

    [Fact(DisplayName = "takes the first occurrence of a key")]
    public void FirstOccurrenceWins()
    {
        var o = NativeLaunch.Parse(["server=1.1.1.1", "server=2.2.2.2", "port=5070"]);
        Assert.Equal("1.1.1.1", o.Server);
        Assert.Equal(5070, o.Port);
    }

    [Fact(DisplayName = "is a plain launch, with no account and no step, when nothing is given")]
    public void PlainLaunch()
    {
        var o = NativeLaunch.Parse([]);
        Assert.Empty(o.ExtraAccounts);
        Assert.Empty(o.Script);
        Assert.False(o.IsEphemeral);
        Assert.False(o.Synthetic || o.Silent || o.AutoRegister || o.AutoAnswer);
    }

    [Theory(DisplayName = "ignores a port that is not a number")]
    [InlineData("port=abc")]
    [InlineData("port=65536")]
    [InlineData("port=-1")]
    [InlineData("port=")]
    public void IgnoresBadPort(string token) => Assert.Null(NativeLaunch.Parse([token]).Port);

    [Theory(DisplayName = "leaves the transport unset when it is neither udp nor tcp")]
    [InlineData("transport=tls")]
    [InlineData("transport=")]
    public void IgnoresBadTransport(string token) => Assert.Null(NativeLaunch.Parse([token]).Tcp);

    [Theory(DisplayName = "reads a flag as on only for 1 or true")]
    [InlineData("synthetic=1", true)]
    [InlineData("synthetic=true", true)]
    [InlineData("synthetic=yes", false)]
    [InlineData("synthetic=0", false)]
    [InlineData("synthetic=TRUE", false)]
    public void Flags(string token, bool on) => Assert.Equal(on, NativeLaunch.Parse([token]).Synthetic);

    [Fact(DisplayName = "keeps a plus in a password and decodes percent escapes")]
    public void DecodesLikeDecodeUriComponent()
    {
        var o = NativeLaunch.Parse(["accounts=1001:a+b%3Ac", "server=%31.2.3.4", "unknown=1", "stray"]);
        Assert.True(o.ExtraAccounts[0].Password == "a+b:c", "password differs");
        Assert.Equal("1.2.3.4", o.Server);
    }
}
