using Demo.Core.Kit;
using Demo.Core.Model;
using Demo.Core.Phone;
using Demo.Core.Tests.Support;
using Demo.Core.View;
using Xunit;

namespace Demo.Core.Tests.Model;

// Port of the native-phone tests of platforms/expo/wise_sip_demo/src/phone/__tests__/native.test.ts (startApp).
public class LiveAppTests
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

    [Fact(DisplayName = "drives the phone it is given and runs the launch script over it")]
    public async Task DrivesGivenPhone()
    {
        var (clock, phone) = FakeNative();
        var app = await LiveApp.Start(Launched("accounts=1001:test1001&script=wait=3,call-audio=1003,wait-calls=1,wait=1"), phone, null, clock);
        await app.ScriptDone;
        Assert.Same(phone, app.Phone);
        Assert.Same(phone, app.Model.Phone);
        var v = ViewStateMapper.ToViewState(app.Model);
        Assert.Equal(
            Dump.Of(new[] { new object[] { "1001@127.0.0.1", "registered" } }),
            Dump.Of(v.Accounts.Select(a => new object[] { a.Label, a.Registration is Demo.Core.Kit.RegistrationState.Registered ? "registered" : a.Registration.ToString()! })));
        Assert.Equal(new Demo.Core.Kit.CallState.Active(false, false, false), v.Call.Status);
    }

    [Fact(DisplayName = "registers the accounts saved in the store when the launch gives none, and invents none")]
    public async Task SavedAccounts()
    {
        var (clock, phone) = FakeNative();
        var store = await AccountStore.Open(new MemoryStorage(), new InMemorySecretStore());
        await store.Save(AccountProfiles.MakeDraft(label: "Office", user: "1011", password: "secret", domain: "127.0.0.1", portText: "5070", register: true));
        var saved = await LiveApp.Start(new LaunchOptions(), phone, store, clock);
        await ScriptRunner.VirtualSleep(clock)(1000);
        Assert.Equal(
            Dump.Of(new[] { new object[] { "Office", true } }),
            Dump.Of(ViewStateMapper.ToViewState(saved.Model).Accounts.Select(a => new object[] { a.Label, a.Registration is Demo.Core.Kit.RegistrationState.Registered })));

        var (bareClock, barePhone) = FakeNative();
        var empty = await AccountStore.Open(new MemoryStorage(), new InMemorySecretStore());
        var none = await LiveApp.Start(new LaunchOptions(), barePhone, empty, bareClock);
        await none.ScriptDone;
        Assert.Empty(ViewStateMapper.ToViewState(none.Model).Accounts);
    }
}
