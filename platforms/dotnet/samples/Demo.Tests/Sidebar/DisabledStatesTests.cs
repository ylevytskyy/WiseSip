using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Avalonia.VisualTree;
using Demo.Core.Model;
using Demo.Core.Phone;
using Demo.Core.View;
using Demo.Design;
using Demo.Sidebar;
using Demo.Tests.Look;
using Xunit;

namespace Demo.Tests.Sidebar;

// Sidebar.tsx:19-26: the source switch is enabled only while the phone can change source (no account made, no call) and Recents.tsx:23,66:
// a recent row redials only while no account has a call.
public class DisabledStatesTests
{
    private static readonly string[] Args = ["accounts=1001:test1001", "clock=" + LookStates.Clock, "theme=dark", "lang=en", "capture=flat"];

    private static LookWindow Open(string script) => LookHarness.OpenArgs([.. Args, "script=" + script]);

    private const string CallThenHangUp = "wait=3,call-audio=1003,wait-calls=1,wait=1,hang-up,wait=2";

    private static IReadOnlyList<PressableScale> Segments(Control root) =>
        (root as SourceSwitchView ?? root.GetVisualDescendants().OfType<SourceSwitchView>().Single()).GetVisualDescendants().OfType<PressableScale>().ToList();

    [AvaloniaFact(DisplayName = "the recent rows redial while idle and are disabled during a call")]
    public void RecentsAreDisabledDuringACall()
    {
        using var idle = Open(CallThenHangUp);
        Assert.True(idle.Launch.Observer.State.Recents.Records.Count > 0, "a call has been made");
        Assert.True(ViewStates.IsCallIdle(idle.Launch.Observer.State.Call));
        var rows = idle.FindAll("recent-row");
        Assert.NotEmpty(rows);
        Assert.All(rows, r => Assert.True(r.IsEffectivelyEnabled, "a row redials while idle"));

        using var busy = Open(CallThenHangUp + ",call-audio=1003,wait-calls=1,wait=1");
        Assert.False(ViewStates.IsCallIdle(busy.Launch.Observer.State.Call));
        var busyRows = busy.FindAll("recent-row");
        Assert.NotEmpty(busyRows);
        Assert.All(busyRows, r => Assert.False(r.IsEffectivelyEnabled, "a row cannot redial during a call"));
    }

    [AvaloniaFact(DisplayName = "the source segments are disabled once an account is registered and during a call")]
    public void SourceSwitchIsDisabledWhileTheAccountsAreMade()
    {
        using var idle = Open("wait=3");
        Assert.False(idle.Launch.Observer.State.Dialer.CanChangeSource);
        Assert.True(ViewStates.IsCallIdle(idle.Launch.Observer.State.Call));
        var segments = Segments(idle.Find("sidebar")!);
        Assert.Equal(2, segments.Count);
        Assert.All(segments, s => Assert.False(s.IsEffectivelyEnabled, "idle but the accounts are made"));

        using var busy = Open("wait=3,call-audio=1003,wait-calls=1,wait=1");
        Assert.False(ViewStates.IsCallIdle(busy.Launch.Observer.State.Call));
        Assert.All(Segments(busy.Find("sidebar")!), s => Assert.False(s.IsEffectivelyEnabled, "during a call"));
    }

    [AvaloniaFact(DisplayName = "the source segments are enabled while the phone can change the source and no call exists")]
    public void SourceSwitchIsEnabledBeforeAnyAccountIsMade()
    {
        var clock = new ManualClock(0);
        var model = PhoneModel.Create(new PhoneModelOptions(new SimulatedPhone(new SimulatedOptions { Clock = clock }), Clock: clock)).GetAwaiter().GetResult();
        using var observer = new PhoneModelObserver(model);
        Assert.True(observer.State.Dialer.CanChangeSource);
        var view = new SourceSwitchView { DataContext = observer };
        var window = new Window { Width = 300, Height = 100, Content = view };
        window.Show();
        Avalonia.Threading.Dispatcher.UIThread.RunJobs();
        Assert.All(Segments(view), s => Assert.True(s.IsEffectivelyEnabled));
        window.Close();
    }
}
