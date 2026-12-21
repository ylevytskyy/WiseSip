using Demo.Core.Kit;
using Demo.Core.Model;
using Demo.Core.Tests.Support;
using Demo.Core.View;
using Xunit;
using PhoneCallState = Demo.Core.Kit.CallState;

namespace Demo.Core.Tests.Model;

// Port of platforms/expo/wise_sip_demo/src/model/__tests__/web.test.ts (slice P4).
public class WebTests
{
    private const string Clock = "clock=2026-01-01T07:05:13";

    private static ViewState View(WebApp app) => ViewStateMapper.ToViewState(app.Model);

    // describe: the web build launched by its address
    [Fact(DisplayName = "starts like the macOS demo without a saved account: nothing registered, no calls, a sign-in form to fill")]
    public async Task StartsEmpty()
    {
        var app = await Web.StartWebApp("");
        await app.ScriptDone;
        var v = View(app);
        Assert.Empty(v.Accounts);
        Assert.False(v.IsRegistered);
        Assert.Empty(v.Call.Rows);
        Assert.Equal("", v.SignIn.User);
        Assert.Equal("", v.SignIn.Server);
        Assert.Equal("5060", v.SignIn.PortText);
        Assert.False(v.SignIn.CanRegister);
        Assert.Equal(["WiseSipDemo started"], v.Log.Select(e => e.Text).ToArray());
    }

    [Fact(DisplayName = "registers the accounts of the address at 127.0.0.1:5070 and runs its script on a frozen clock")]
    public async Task RegistersAndRunsScript()
    {
        var app = await Web.StartWebApp("?accounts=1001:test1001&" + Clock + "&script=wait=3,call-audio=1003,wait-calls=1,wait=4");
        await app.ScriptDone;
        var v = View(app);
        Assert.Equal(
            Dump.Of(new[] { new object[] { "1001@127.0.0.1", 5070, new RegistrationState.Registered(3599) } }),
            Dump.Of(v.Accounts.Select(a => new object[] { a.Label, a.Port, a.Registration })));
        Assert.Equal(new PhoneCallState.Active(false, false, false), v.Call.Status);
        Assert.Equal(
            Dump.Of(new[] { new object?[] { "1003", 4 } }),
            Dump.Of(v.Call.Rows.Select(r => new object?[] { r.Peer, r.ElapsedSeconds })));
        Assert.Equal(0.25, v.Call.RemoteLevel);
        Assert.Equal(
            Dump.Of(new[]
            {
                new[] { "07:05:13", "WiseSipDemo started" },
                ["07:05:13", "registering 1001@127.0.0.1:5070 over UDP"],
                ["07:05:13", "1001: registered, expires in 3599 s"],
                ["07:05:16", "1001: calling 1003"],
            }),
            Dump.Of(v.Log.Select(e => new[] { e.Time, e.Text }).Take(4)));
    }

    [Fact(DisplayName = "shows the counters of a real Core after a 4 s video call, and none moving while it is held")]
    public async Task ShowsCounters()
    {
        var app = await Web.StartWebApp("?accounts=1001:test1001&" + Clock + "&script=wait=3,call=1003,wait-calls=1,wait=4");
        await app.ScriptDone;
        // Reference/video-call.png reads 159 and 154 audio packets, 261 and 259 video packets, 48 and 47 pictures, 273 KB.
        var c = View(app).Stats!.Counters!;
        Assert.Equal(160, c.AudioRtpSent);
        Assert.Equal(155, c.AudioRtpReceived);
        Assert.Equal(261, c.VideoRtpSent);
        Assert.Equal(259, c.VideoRtpReceived);
        Assert.Equal(48, c.VideoFramesEncoded);
        Assert.Equal(47, c.VideoFramesDecoded);
        Assert.Equal(261 * 1256, c.VideoBytesSent);
        var held = await Web.StartWebApp("?accounts=1001:test1001&" + Clock + "&script=wait=3,call=1003,wait-calls=1,wait=4,hold,wait=2");
        await held.ScriptDone;
        var s = View(held).Stats;
        Assert.Equal(160, s!.Counters!.AudioRtpSent);
        var last = s.Rates.Last();
        Assert.Equal(0, last.VideoKbitOut);
        Assert.Equal(0, last.FpsIn);
        Assert.Equal(0, last.FpsOut);
        Assert.Equal(0, last.AudioPacketsIn);
    }

    [Fact(DisplayName = "does not move the frozen clock by itself")]
    public async Task FrozenClock()
    {
        var app = await Web.StartWebApp("?accounts=1001:test1001&" + Clock);
        await app.ScriptDone;
        // TS waits 50 ms of real time here; the C# Core has no real timers on a ManualClock, so a real wait proves the same.
        await Task.Delay(50, TestContext.Current.CancellationToken);
        Assert.False(View(app).IsRegistered);
    }

    [Fact(DisplayName = "lists a second account and registers both")]
    public async Task TwoAccounts()
    {
        var app = await Web.StartWebApp("?accounts=1001:test1001,1003:test1003&" + Clock + "&script=wait=4");
        await app.ScriptDone;
        Assert.Equal(
            Dump.Of(new[] { new object[] { "1001@127.0.0.1", new RegistrationState.Registered(3599) }, new object[] { "1003@127.0.0.1", new RegistrationState.Registered(3599) } }),
            Dump.Of(View(app).Accounts.Select(a => new object[] { a.Label, a.Registration })));
    }

    [Fact(DisplayName = "rings account 1001 with a video call from 1003 at the time of incoming=")]
    public async Task IncomingRings()
    {
        var app = await Web.StartWebApp("?accounts=1001:test1001&incoming=1003:6&" + Clock + "&script=wait=8");
        await app.ScriptDone;
        var v = View(app);
        Assert.Equal(new PhoneCallState.Incoming("sip:1003@172.20.0.2", true), v.Call.Status);
        Assert.Equal("07:05:19", v.Log.Last().Time);
        Assert.Equal("1001: incoming call from sip:1003@172.20.0.2 (video)", v.Log.Last().Text);
    }

    [Fact(DisplayName = "shows two preview calls of Alice Moreau and Bohdan Kovalenko, merged, answered 20 and 27 s before the script ends")]
    public async Task TwoPreviewCalls()
    {
        var app = await Web.StartWebApp("?accounts=1001:test1001&preview=2&" + Clock + "&script=wait=3");
        await app.ScriptDone;
        var v = View(app);
        Assert.Equal(
            Dump.Of(new[]
            {
                new object?[] { "1171@127.0.0.1", "Alice Moreau", CallMode.Merged, true, 23 },
                new object?[] { "1172@127.0.0.1", "Bohdan Kovalenko", CallMode.Merged, true, 30 },
            }),
            Dump.Of(v.Call.Rows.Select(r => new object?[] { r.AccountLabel, r.Peer, r.Mode, r.Video, r.ElapsedSeconds })));
        Assert.False(v.Call.CanMerge);
        // As in the Swift demo, whose preview calls have no phone behind them: the stage's status is the dialer account's, and no stats run.
        Assert.Equal(new PhoneCallState.Idle(), v.Call.Status);
        Assert.Null(v.Stats);
        Assert.Equal(["1001@127.0.0.1"], v.Accounts.Select(a => a.Label).ToArray());
        Assert.Equal(
            ["WiseSipDemo started", "registering 1001@127.0.0.1:5070 over UDP", "1001: registered, expires in 3599 s"],
            v.Log.Select(e => e.Text).ToArray());
    }

    [Fact(DisplayName = "shows four preview calls with a merge to offer, one held and one audio call")]
    public async Task FourPreviewCalls()
    {
        var app = await Web.StartWebApp("?accounts=1001:test1001&preview=4&" + Clock + "&script=wait=3");
        await app.ScriptDone;
        var v = View(app);
        Assert.Equal([CallMode.Merged, CallMode.Merged, CallMode.Held, CallMode.Merged], v.Call.Rows.Select(r => r.Mode).ToArray());
        Assert.True(v.Call.CanMerge);
        Assert.Equal([true, true, true, false], v.Call.Tiles.Select(t => t.HasPicture).ToArray());
    }

    [Fact(DisplayName = "seeds saved profiles from the address (label:user:password:on|off) and registers the ones switched on")]
    public async Task SeedsProfiles()
    {
        var app = await Web.StartWebApp(
            "?profiles=" + Uri.EscapeDataString("Alice (1171):1171:test1171:on,Bob (1172):1172:test1172:on,Spare (1173):1173:test1173:off") + "&" + Clock + "&script=wait=4");
        await app.ScriptDone;
        var v = View(app);
        Assert.Equal(
            Dump.Of(new[] { new object[] { "Alice (1171)", new RegistrationState.Registered(3599) }, new object[] { "Bob (1172)", new RegistrationState.Registered(3599) } }),
            Dump.Of(v.Accounts.Select(a => new object[] { a.Label, a.Registration })));
        Assert.Equal(
            Dump.Of(new[]
            {
                new object[] { "Alice (1171)", "1171", "127.0.0.1", 5070, true },
                new object[] { "Bob (1172)", "1172", "127.0.0.1", 5070, true },
                new object[] { "Spare (1173)", "1173", "127.0.0.1", 5070, false },
            }),
            Dump.Of(app.Model.AccountStore.Profiles.Select(p => new object[] { p.Label, p.User, p.Domain, p.Port, p.Register })));
        Assert.Equal("test1171", await app.Model.LoadPassword(app.Model.AccountStore.Profiles[0].Id));
        Assert.Null(v.AccountEditor);
    }

    [Fact(DisplayName = "opens the account editor with editor=1")]
    public async Task OpensEditor()
    {
        var app = await Web.StartWebApp("?profiles=" + Uri.EscapeDataString("Alice:1171:pw:on") + "&editor=1&" + Clock + "&script=wait=4");
        await app.ScriptDone;
        Assert.Equal(
            Dump.Of(new[] { new object[] { "Alice", true, new RegistrationState.Registered(3599) } }),
            Dump.Of(View(app).AccountEditor!.Profiles.Select(p => new object[] { p.Label, p.On, p.Registration })));
    }
}
