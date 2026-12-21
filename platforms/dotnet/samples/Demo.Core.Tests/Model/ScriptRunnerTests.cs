using Demo.Core.Kit;
using Demo.Core.Model;
using Demo.Core.Tests.Support;
using Demo.Core.View;
using Xunit;
using PhoneCallState = Demo.Core.Kit.CallState;

namespace Demo.Core.Tests.Model;

// Port of platforms/expo/wise_sip_demo/src/model/__tests__/launch.test.ts (slice P4).
public class ScriptRunnerTests
{
    private const string K1 = "1001@127.0.0.1";
    private const string K3 = "1003@127.0.0.1";

    /// <summary>Runs a --script value on a rig, with the rig's manual clock moving as the script waits.</summary>
    private static Task Run(RigInstance rig, string script) =>
        ScriptRunner.RunScript(rig.Model, Launch.ParseScript(script), ScriptRunner.VirtualSleep(rig.Clock));

    private static List<string> Texts(RigInstance rig) => rig.View().Log.Select(e => e.Text).ToList();

    // describe: the launch script on a manual clock
    [Fact(DisplayName = "lets the registration finish while it waits, then dials from the dialer and waits for the far end to answer")]
    public async Task DialsFromDialer()
    {
        var rig = await Rig.MakeRig();
        await Run(rig, "wait=3,call=1003,wait-calls=1,wait=4");
        var v = rig.View();
        Assert.True(v.IsRegistered);
        Assert.Equal(new PhoneCallState.Active(true, false, false), v.Call.Status);
        Assert.Equal(
            Dump.Of(new[] { new object[] { K1, "1003", Direction.Outgoing, 4 } }),
            Dump.Of(v.Call.Rows.Select(r => new object?[] { r.AccountLabel, r.Peer, r.Direction, r.ElapsedSeconds })));
        // 3 s of waiting, 0.5 s to ring and 1.5 s to answer, then 4 s of call.
        Assert.Equal(Rig.Start, rig.Clock.Now() - 9 * 1000);
    }

    [Fact(DisplayName = "dials audio only with call-audio")]
    public async Task DialsAudioOnly()
    {
        var rig = await Rig.MakeRig();
        await Run(rig, "wait=3,call-audio=1003,wait-calls=1");
        Assert.Equal(new PhoneCallState.Active(false, false, false), rig.View().Call.Status);
    }

    [Fact(DisplayName = "has the far end speak at the level given while the call runs and is not held")]
    public async Task FarEndSpeaks()
    {
        var rig = await Rig.MakeRig(new RigOptions { Model = o => o with { FarEndLevel = 0.25 } });
        Assert.Equal(0, rig.View().Call.RemoteLevel);
        await Run(rig, "wait=3,call-audio=1003,wait-calls=1,wait=1");
        Assert.Equal(0.25, rig.View().Call.RemoteLevel);
        await Run(rig, "hold,wait=1");
        Assert.Equal(0, rig.View().Call.RemoteLevel);
        await Run(rig, "resume,wait=1");
        Assert.Equal(0.25, rig.View().Call.RemoteLevel);
        await Run(rig, "hang-up,wait=1");
        Assert.Equal(0, rig.View().Call.RemoteLevel);
    }

    [Fact(DisplayName = "holds once for hold and resumes only a held call for resume")]
    public async Task HoldsOnce()
    {
        var rig = await Rig.MakeRig();
        await Run(rig, "wait=3,call=1003,wait-calls=1,hold,hold,wait=2");
        var status = Assert.IsType<PhoneCallState.Active>(rig.View().Call.Status);
        Assert.True(status.Held);
        Assert.Single(Texts(rig), t => t.Contains("on hold", StringComparison.Ordinal));
        await Run(rig, "resume,resume,wait=1");
        status = Assert.IsType<PhoneCallState.Active>(rig.View().Call.Status);
        Assert.False(status.Held);
    }

    [Fact(DisplayName = "warns and goes on when 30 s pass before enough calls are active")]
    public async Task WarnsAfter30Seconds()
    {
        var rig = await Rig.MakeRig();
        var before = rig.Clock.Now();
        await Run(rig, "wait=1,wait-calls=2");
        Assert.True(rig.Clock.Now() - before >= 31 * 1000);
        Assert.True(rig.Clock.Now() - before < 32 * 1000);
        Assert.Equal("script: 2 calls not reached in 30 s (0 active)", Texts(rig).Last());
        Assert.Equal(LogKind.Warning, rig.View().Log.Last().Kind);
    }

    [Fact(DisplayName = "mutes, switches the camera, sends tones and hangs up")]
    public async Task MutesCameraTonesHangUp()
    {
        var rig = await Rig.MakeRig();
        await Run(rig, "wait=3,call=1003,wait-calls=1,mute,camera-off,digits=12#,wait=1");
        Assert.True(rig.Sim.IsMuted(K1));
        Assert.False(rig.Sim.IsCameraEnabled(K1));
        Assert.Equal("12#", rig.Sim.SentDigits(K1 + "/1"));
        await Run(rig, "unmute,camera-on,hang-up,wait=1");
        Assert.False(rig.Sim.IsMuted(K1));
        Assert.True(rig.Sim.IsCameraEnabled(K1));
        Assert.Equal(new PhoneCallState.Idle(), rig.View().Call.Status);
        Assert.Equal(
            Dump.Of(new[] { new object[] { "1003", "Answered" } }),
            Dump.Of(rig.View().Recents.Records.Select(r => new object[] { r.Peer, r.Outcome.GetType().Name })));
    }

    [Fact(DisplayName = "answers and declines the ringing call, and lets an account dial and answer by its user")]
    public async Task AnswersDeclinesPerAccount()
    {
        var rig = await Rig.MakeRig();
        await Run(rig, "wait=1,call-from=1003:1005,wait=1");
        rig.Sim.InjectIncoming(K1, "sip:1003@172.20.0.2", true);
        await Run(rig, "wait=1");
        Assert.Equal(
            Dump.Of(new[] { new object[] { K3, CallPhase.Active }, new object[] { K1, CallPhase.Incoming } }),
            Dump.Of(rig.View().Call.Rows.Select(r => new object[] { r.AccountLabel, r.Phase })));
        await Run(rig, "answer=1001,wait-calls=2,wait=1");
        Assert.Equal([CallPhase.Active, CallPhase.Active], rig.View().Call.Rows.Select(r => r.Phase).ToArray());
        await Run(rig, "hold=1003,wait=1");
        Assert.Equal(CallMode.Held, rig.View().Call.Rows.First(r => r.AccountLabel.StartsWith("1003", StringComparison.Ordinal)).Mode);
        await Run(rig, "resume=1003,wait=1");
        Assert.Equal(CallMode.Private, rig.View().Call.Rows.First(r => r.AccountLabel.StartsWith("1003", StringComparison.Ordinal)).Mode);
        await Run(rig, "hang-up=1003,wait=1");
        Assert.Equal([K1], rig.View().Call.Rows.Select(r => r.AccountLabel).ToArray());
        await Run(rig, "hang-up=1001,wait=1");
        Assert.Empty(rig.View().Call.Rows);
        rig.Sim.InjectIncoming(K1, "sip:1003@172.20.0.2", true);
        await Run(rig, "wait=1,decline");
        Assert.Empty(rig.View().Call.Rows);
        Assert.Equal("call declined on 1001@127.0.0.1", Texts(rig).Last());
        rig.Sim.InjectIncoming(K1, "sip:1003@172.20.0.2", true);
        await Run(rig, "wait=1,answer-audio,wait=1");
        Assert.Equal(new PhoneCallState.Active(false, false, false), rig.View().Call.Status);
    }

    [Fact(DisplayName = "merges and splits calls of two accounts")]
    public async Task MergesAndSplits()
    {
        var rig = await Rig.MakeRig();
        await Run(rig, "wait=1,call-from=1001:1003,wait=1,call-from=1003:1001,wait-calls=2,merge,wait=1");
        Assert.Equal([CallMode.Merged, CallMode.Merged], rig.View().Call.Rows.Select(r => r.Mode).ToArray());
        await Run(rig, "split=1001,wait=1");
        Assert.Equal([CallMode.Private, CallMode.Held], rig.View().Call.Rows.Select(r => r.Mode).ToArray());
    }

    [Fact(DisplayName = "warns about an account that is not there, and ignores screenshot")]
    public async Task WarnsUnknownAccount()
    {
        var rig = await Rig.MakeRig();
        await Run(rig, "wait=1,hold=9999,screenshot");
        Assert.Equal("script: no account 9999", Texts(rig).Last());
        Assert.Equal(LogKind.Warning, rig.View().Log.Last().Kind);
        Assert.DoesNotContain(Texts(rig), t => t.Contains("screenshot", StringComparison.Ordinal));
    }
}
