using Demo.Core.Model;
using Demo.Core.Phone;
using Demo.Core.Tests.Support;
using Demo.Core.View;
using Xunit;
using KitRegistrationState = Demo.Core.Kit.RegistrationState;
using PhoneCallState = Demo.Core.Kit.CallState;

namespace Demo.Core.Tests.Model;

// Port of platforms/expo/wise_sip_demo/src/model/__tests__/phoneModel.test.ts, the part of slice P3: 'switching accounts off' (:516-557)
// and 'shutting the model down' (:658-673).
public class PhoneModelAccountsTests
{
    private const string K1 = "1001@127.0.0.1";
    private const string K3 = "1003@127.0.0.1";

    private static string[][] Lines(IEnumerable<LogEntryView> log) => log.Select(e => new[] { e.Time, e.Kind.TsName(), e.Text }).ToArray();

    /// <summary>Both accounts registered; the clock is 300 ms on.</summary>
    private static async Task<RigInstance> Registered()
    {
        var rig = await Rig.MakeRig();
        await rig.Advance(300);
        return rig;
    }

    /// <summary>1001 has dialed 1003 with video and been answered.</summary>
    private static async Task<RigInstance> InCall()
    {
        var rig = await Registered();
        rig.Model.Actions.SetTarget("1003");
        rig.Model.Actions.Call(true);
        await rig.Advance(0);
        await rig.Advance(2000);
        return rig;
    }

    /// <summary>Stands in for Object.create(new SimulatedPhone) with createAccounts overridden to fail.</summary>
    private sealed class FailingStartPhone(IWiseSipPhone inner) : IWiseSipPhone
    {
        public async Task CreateAccounts(AccountsOptions options)
        {
            await Task.CompletedTask;
            throw new PhoneException(PhoneError.AbiMismatch);
        }

        public Task<PhoneError?> Stop() => inner.Stop();
        public Task<IReadOnlyList<Account>> List() => inner.List();
        public Task<IReadOnlyList<CallInfo>> Calls() => inner.Calls();
        public Task<string> Add(Account account) => inner.Add(account);
        public Task Remove(string phone) => inner.Remove(phone);
        public Task<string> StartCall(string phone, string target, bool video) => inner.StartCall(phone, target, video);
        public Task Answer(string call, bool video) => inner.Answer(call, video);
        public Task Decline(string call) => inner.Decline(call);
        public Task HangUp(string call) => inner.HangUp(call);
        public Task Hold(string call) => inner.Hold(call);
        public Task Resume(string call) => inner.Resume(call);
        public Task SendDtmf(string call, string digits) => inner.SendDtmf(call, digits);
        public Task Merge(IReadOnlyList<string> calls) => inner.Merge(calls);
        public Task Split(string call) => inner.Split(call);
        public Task Focus(string call) => inner.Focus(call);
        public Task SetMuted(string phone, bool muted) => inner.SetMuted(phone, muted);
        public Task SetCameraEnabled(string phone, bool enabled) => inner.SetCameraEnabled(phone, enabled);
        public Task<CallStats?> Stats(string call) => inner.Stats(call);
        public Action Subscribe(Action<PhoneEvent> listener) => inner.Subscribe(listener);
    }

    // describe: switching accounts off
    [Fact(DisplayName = "unregisters every account: the list empties, the lines are logged, the phone is stopped")]
    public async Task UnregistersEveryAccount()
    {
        var rig = await Registered();
        rig.Model.Unregister();
        await rig.Advance(0);
        var v = rig.View();
        Assert.Empty(v.Accounts);
        Assert.False(v.IsRegistered);
        Assert.Equal(new KitRegistrationState.Idle(), v.Registration);
        Assert.Equal(
            Dump.Of(new[] { new[] { "07:05:13", "info", "unregistering 1001@127.0.0.1" }, new[] { "07:05:13", "info", "unregistering 1003@127.0.0.1" } }),
            Dump.Of(Lines(v.Log).TakeLast(2)));
        var refused = await Assert.ThrowsAsync<PhoneException>(() => rig.Sim.Add(new Account("x", "", "d", 5060, Transport.Udp, null)));
        Assert.Equal(PhoneError.Stopped, refused.Error);
    }

    [Fact(DisplayName = "keeps an account that has a call, and says so in a toast")]
    public async Task KeepsAccountWithCall()
    {
        var rig = await InCall();
        rig.Model.Unregister();
        await rig.Advance(0);
        var v = rig.View();
        Assert.Equal([K1], v.Accounts.Select(a => a.Id).ToArray());
        Assert.IsType<PhoneCallState.Active>(v.Call.Status);
        Assert.Equal(Dump.Of(new ToastView("accountEditorRegisterBusy", [], "phone.fill")), Dump.Of(v.Toast));
    }

    [Fact(DisplayName = "tells when the phone cannot be started: an error line each, a toast, a failed registration")]
    public async Task TellsWhenPhoneCannotStart()
    {
        var rig = await Rig.MakeRig(new RigOptions { Model = o => o with { Phone = new FailingStartPhone(o.Phone) } });
        var v = rig.View();
        Assert.Equal(
            Dump.Of(new[]
            {
                new[] { "07:05:13", "error", "could not start the phone of 1001@127.0.0.1: abiMismatch" },
                new[] { "07:05:13", "error", "could not start the phone of 1003@127.0.0.1: abiMismatch" },
            }),
            Dump.Of(Lines(v.Log).Skip(1)));
        Assert.Equal(Dump.Of(new ToastView("toastCouldNotStartPhone", [], "exclamationmark.triangle.fill")), Dump.Of(v.Toast));
        Assert.Equal(new KitRegistrationState.Failed("could not start the phone"), v.Registration);
        Assert.Empty(v.Accounts);
    }

    // New test, no TS counterpart: Close of an account whose phone.remove completes at once (TS always yields there) must not leave
    // its removal recorded, or the Accounts would never be retired.
    [Fact(DisplayName = "stops the Accounts once the last account is switched off, although its removal completed at once")]
    public async Task RetiresAccountsAfterSynchronousRemoval()
    {
        // Two accounts: the first removal must not stay recorded, or the second one's retire would see it and never stop the Accounts.
        var rig = await EditorRig.MakeEditorRig(new EditorRigOptions
        {
            Profiles = [d => d with { Label = "Alice (1171)", User = "1171" }, d => d with { Label = "Bob (1172)", User = "1172" }],
        });
        var ids = rig.Store.Profiles.Select(p => p.Id).ToList();
        foreach (var id in ids) await rig.Model.SetRegister(true, id);
        await rig.Advance(0);
        await rig.Advance(300);
        foreach (var id in ids) await rig.Model.SetRegister(false, id);
        await rig.Advance(0);
        var refused = await Assert.ThrowsAsync<PhoneException>(() => rig.Sim.Add(new Account("x", "", "d", 5060, Transport.Udp, null)));
        Assert.Equal(PhoneError.Stopped, refused.Error);
    }

    // describe: shutting the model down (a JavaScript reload or an unmount)
    [Fact(DisplayName = "stops the phone, so no account stays registered and the phone takes a new Accounts")]
    public async Task ShutdownStopsPhone()
    {
        var rig = await Registered();
        Assert.Equal(2, (await rig.Sim.List()).Count);
        await rig.Model.Shutdown();
        Assert.Empty(await rig.Sim.List());
        await rig.Advance(5000);
        await rig.Sim.CreateAccounts(new AccountsOptions(MediaMode.Synthetic));
    }

    [Fact(DisplayName = "is harmless to ask twice")]
    public async Task ShutdownTwice()
    {
        var rig = await Registered();
        await rig.Model.Shutdown();
        await rig.Model.Shutdown();
    }
}
