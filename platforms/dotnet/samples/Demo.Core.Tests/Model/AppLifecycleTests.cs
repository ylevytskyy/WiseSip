using Demo.Core.Kit;
using Demo.Core.Model;
using Demo.Core.Phone;
using Demo.Core.Tests.Support;
using Xunit;

namespace Demo.Core.Tests.Model;

// Port of platforms/expo/wise_sip_demo/src/view/__tests__/appLifecycle.test.ts.
public class AppLifecycleTests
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

    private static async Task<LiveApp> Started(SimulatedPhone phone, ManualClock clock)
    {
        var app = await LiveApp.Start(Launched("accounts=1001:test1001"), phone, null, clock);
        await Rig.Flush();
        await ScriptRunner.VirtualSleep(clock)(1000);
        return app;
    }

    [Fact(DisplayName = "is handed to the screen once started, and shut down when the screen goes")]
    public async Task HandedOverThenShutDown()
    {
        var (clock, phone) = FakeNative();
        var app = await Started(phone, clock);
        var seen = new List<IRunningApp>();
        var leave = AppLifecycle.Launch(() => Task.FromResult<IRunningApp>(app), seen.Add);
        await Rig.Flush();
        Assert.Equal<IRunningApp>([app], seen);
        Assert.Single(await phone.List());
        leave();
        await Rig.Flush();
        Assert.Empty(await phone.List());
    }

    [Fact(DisplayName = "is shut down at once, and never handed over, when the screen has gone before it started")]
    public async Task ShutDownWhenScreenGone()
    {
        var (clock, phone) = FakeNative();
        var app = await Started(phone, clock);
        var finish = new TaskCompletionSource<IRunningApp>();
        var seen = new List<IRunningApp>();
        var leave = AppLifecycle.Launch(() => finish.Task, seen.Add);
        leave();
        finish.SetResult(app);
        await Rig.Flush();
        Assert.Empty(seen);
        Assert.Empty(await phone.List());
    }
}
