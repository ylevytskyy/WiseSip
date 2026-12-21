using Demo.Core.Kit;
using Demo.Core.Tests.Support;
using Demo.Core.View;
using Xunit;

namespace Demo.Core.Tests.Model;

// Port of platforms/expo/wise_sip_demo/src/model/__tests__/phoneModel.test.ts, the part of slice P1: 'registering the launch accounts'
// (:7-40) and the dialer tests at :560 and :622. P2 and P3 port the other groups.
public class PhoneModelTests
{
    private static string[][] Lines(IEnumerable<LogEntryView> log) => log.Select(e => new[] { e.Time, e.Kind.TsName(), e.Text }).ToArray();

    /// <summary>Both accounts registered; the clock is 300 ms on.</summary>
    private static async Task<RigInstance> Registered()
    {
        var rig = await Rig.MakeRig();
        await rig.Advance(300);
        return rig;
    }

    // describe: registering the launch accounts
    [Fact(DisplayName = "lists each account as Offline, with the registering lines in the log, until the registrar answers")]
    public async Task ListsEachAccountAsOfflineUntilTheRegistrarAnswers()
    {
        var rig = await Rig.MakeRig();
        var v = rig.View();
        Assert.False(v.IsRegistered);
        Assert.Equal(new RegistrationState.Idle(), v.Registration);
        Assert.Equal(
            Dump.Of(new AccountView[]
            {
                new("1001@127.0.0.1", "1001@127.0.0.1", "1001", "127.0.0.1", 5070, Transport.Udp, "1001 · UDP", new RegistrationState.Idle()),
                new("1003@127.0.0.1", "1003@127.0.0.1", "1003", "127.0.0.1", 5070, Transport.Udp, "1003 · UDP", new RegistrationState.Idle()),
            }),
            Dump.Of(v.Accounts));
        Assert.Equal(
            Dump.Of(new[]
            {
                new[] { "07:05:13", "info", "WiseSipDemo started" },
                new[] { "07:05:13", "info", "registering 1001@127.0.0.1:5070 over UDP" },
                new[] { "07:05:13", "info", "registering 1003@127.0.0.1:5070 over UDP" },
            }),
            Dump.Of(Lines(v.Log)));
    }

    [Fact(DisplayName = "shows both accounts registered, online, once the registrar answers")]
    public async Task ShowsBothAccountsRegisteredOnceTheRegistrarAnswers()
    {
        var rig = await Rig.MakeRig();
        await rig.Advance(300);
        var v = rig.View();
        Assert.True(v.IsRegistered);
        Assert.Equal(new RegistrationState.Registered(3599), v.Registration);
        Assert.Equal(
            Dump.Of(new object?[][]
            {
                ["1001@127.0.0.1", new RegistrationState.Registered(3599), "07:05:13"],
                ["1003@127.0.0.1", new RegistrationState.Registered(3599), "07:05:13"],
            }),
            Dump.Of(v.Accounts.Select(a => new object?[] { a.Id, a.Registration, a.RegisteredAt })));
        Assert.Equal(
            Dump.Of(new[]
            {
                new[] { "07:05:13", "registration", "1001: registered, expires in 3599 s" },
                new[] { "07:05:13", "registration", "1003: registered, expires in 3599 s" },
            }),
            Dump.Of(Lines(v.Log).Skip(3)));
        Assert.Equal("1001@127.0.0.1", v.Dialer.FromAccountId);
    }

    // describe: the dialer
    [Fact(DisplayName = "removes the last digit of the number line")]
    public async Task RemovesTheLastDigitOfTheNumberLine()
    {
        var rig = await Registered();
        rig.Model.Actions.SetTarget("1003");
        rig.Model.Actions.Backspace();
        await rig.Advance(0);
        Assert.Equal("100", rig.View().Dialer.Target);
    }

    [Fact(DisplayName = "hides and shows the sidebar and the inspector")]
    public async Task HidesAndShowsTheSidebarAndTheInspector()
    {
        var rig = await Registered();
        rig.Model.Actions.ToggleSidebar();
        rig.Model.Actions.ToggleInspector();
        Assert.Equal(new ViewState.WindowState(ShowSidebar: false, ShowInspector: false), rig.View().Window);
        rig.Model.Actions.ToggleSidebar();
        Assert.Equal(new ViewState.WindowState(ShowSidebar: true, ShowInspector: false), rig.View().Window);
    }
}
