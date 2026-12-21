using Demo.Core.Kit;
using Demo.Core.Model;
using Demo.Core.Phone;
using Demo.Core.Tests.Support;
using Xunit;

namespace Demo.Core.Tests.Model;

// Port of the EXPO_CALL test of platforms/expo/wise_sip_demo/src/phone/__tests__/native.test.ts (startApp), with the line read as DOTNET_CALL.
public class CallCountersTests
{
    private static LaunchOptions Launched(string query)
    {
        var launch = Launch.ParseLaunchQuery(query);
        launch.Server = "127.0.0.1";
        launch.Port = 5070;
        launch.Synthetic = true;
        launch.AutoRegister = true;
        return launch;
    }

    private static (ManualClock Clock, SimulatedPhone Phone) FakeNative()
    {
        var clock = new ManualClock(Rig.Start);
        return (clock, new SimulatedPhone(new SimulatedOptions { Clock = clock, RegisterDelayMs = 300, RingDelayMs = 500, AnswerDelayMs = 1500 }));
    }

    [Fact(DisplayName = "logs DOTNET_CALL once, with the counters, when a call has decoded 30 pictures and received 100 audio frames")]
    public async Task LogsOnce()
    {
        var (clock, phone) = FakeNative();
        var lines = new List<string>();
        var app = await LiveApp.Start(Launched("accounts=1001:test1001&script=wait=3,call=1003,wait-calls=1,wait=1"), phone, null, clock, lines.Add);
        await app.ScriptDone;
        Assert.DoesNotContain(lines, l => l.StartsWith("DOTNET_CALL", StringComparison.Ordinal));
        await ScriptRunner.VirtualSleep(clock)(5000);
        var counted = lines.Where(l => l.StartsWith("DOTNET_CALL", StringComparison.Ordinal)).ToList();
        Assert.Single(counted);
        var m = System.Text.RegularExpressions.Regex.Match(counted[0], @"^DOTNET_CALL decoded=(\d+) audio_frames=(\d+)$");
        Assert.True(m.Success, "the line has the form DOTNET_CALL decoded=<n> audio_frames=<m>");
        Assert.True(long.Parse(m.Groups[1].Value) >= 30);
        Assert.True(long.Parse(m.Groups[2].Value) >= 100);
    }

    [Fact(DisplayName = "says it again for the next call once the first call is over")]
    public async Task RearmsAndDetaches()
    {
        var (clock, phone) = FakeNative();
        var lines = new List<string>();
        var app = await LiveApp.Start(
            Launched("accounts=1001:test1001&script=wait=3,call=1003,wait-calls=1,wait=6,hang-up,wait=1,call=1003,wait-calls=1,wait=6"), phone, null, clock, lines.Add);
        await app.ScriptDone;
        Assert.Equal(2, lines.Count(l => l.StartsWith("DOTNET_CALL", StringComparison.Ordinal)));
    }
}
