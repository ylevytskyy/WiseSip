using Avalonia;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Demo.Core.View.Layout;
using Demo.Shell;
using Demo.Tests.Look;
using Demo.Tests.Sidebar;
using Xunit;
using Panel = Demo.Core.View.Layout.Panel;

namespace Demo.Tests.Shell.Narrow;

public class NarrowShellTests
{
    private const string One = "accounts=1001:test1001";

    // describe: 1024x768
    [AvaloniaFact(DisplayName = "1024x768 shows the three panes")]
    public void ShowsTheThreePanes()
    {
        using var window = NarrowHost.Open(1024, 768, One, "script=wait=3");
        Assert.NotNull(window.Find("sidebar"));
        Assert.NotNull(window.Find("inspector"));
        Assert.Equal(272, NarrowHost.Box(window, "pane-sidebar").Width);
        Assert.Equal(288, NarrowHost.Box(window, "pane-inspector").Width);
        Assert.Null(window.Find("panel-scrim"));
    }

    // describe: 390x844 and 820x1180
    [AvaloniaTheory(DisplayName = "shows the stage only")]
    [InlineData(390, 844)]
    [InlineData(820, 1180)]
    public void ShowsTheStageOnly(int width, int height)
    {
        using var window = NarrowHost.Open(width, height, One, "script=wait=3");
        Assert.Null(window.Find("sidebar"));
        Assert.Null(window.Find("inspector"));
        Assert.Equal(width, NarrowHost.Box(window, "stage").Width);
        Assert.Contains("Ready to call", SidebarTests.TextsOf(window.Find("stage")!));
    }

    [AvaloniaTheory(DisplayName = "opens the sidebar from the left and closes it")]
    [InlineData(390, 844)]
    [InlineData(820, 1180)]
    public void OpensTheSidebarFromTheLeftAndClosesIt(int width, int height)
    {
        using var window = NarrowHost.Open(width, height, One, "script=wait=3");
        NarrowHost.Press(window, "Dialer");
        Assert.NotNull(window.Find("sidebar"));
        Assert.Null(window.Find("inspector"));
        var panel = NarrowHost.Box(window, "panel-sidebar");
        // Up to 440 pt the panel is the whole window; wider narrow windows keep the 272 sheet and its scrim.
        Assert.Equal([0, width <= 440 ? width : 272], [panel.X, panel.Width]);
        if (panel.Width < width)
        {
            var at = new Point(width - 5, height / 2.0);
            window.Window.MouseDown(at, MouseButton.Left);
            window.Window.MouseUp(at, MouseButton.Left);
            window.Pump();
        }
        else
        {
            NarrowHost.Press(window, "Dialer");
        }
        Assert.Null(window.Find("sidebar"));
        Assert.Null(window.Find("panel-scrim"));
    }

    [AvaloniaTheory(DisplayName = "opens the inspector from the right and closes it by Escape")]
    [InlineData(390, 844)]
    [InlineData(820, 1180)]
    public void OpensTheInspectorFromTheRightAndClosesItByEscape(int width, int height)
    {
        using var window = NarrowHost.Open(width, height, One, "script=wait=3");
        NarrowHost.Press(window, "Statistics and events");
        Assert.NotNull(window.Find("inspector"));
        Assert.Null(window.Find("sidebar"));
        var panel = NarrowHost.Box(window, "panel-inspector");
        Assert.Equal([width, width <= 440 ? width : 288], [panel.X + panel.Width, panel.Width]);
        window.Window.KeyPress(Key.Escape, RawInputModifiers.None, PhysicalKey.Escape, null);
        window.Window.KeyRelease(Key.Escape, RawInputModifiers.None, PhysicalKey.Escape, null);
        window.Pump();
        Assert.Null(window.Find("inspector"));
    }

    [AvaloniaTheory(DisplayName = "the open inspector leaves the two top buttons clear: the sidebar button swaps the panel")]
    [InlineData(390, 844)]
    [InlineData(820, 1180)]
    public void TheSidebarButtonSwapsThePanel(int width, int height)
    {
        using var window = NarrowHost.Open(width, height, One, "script=wait=3");
        NarrowHost.Press(window, "Statistics and events");
        Assert.NotNull(window.Find("inspector"));
        NarrowHost.Press(window, "Dialer");
        Assert.NotNull(window.Find("sidebar"));
        Assert.Null(window.Find("inspector"));
        Assert.Equal(Panel.Sidebar, ShellState.GetOpenPanel(NarrowHost.Shell(window)));
    }

    [AvaloniaTheory(DisplayName = "closes the open panel when the window grows past 1000 pt")]
    [InlineData(390, 844)]
    [InlineData(820, 1180)]
    public void ClosesThePanelWhenTheWindowGrowsPast1000(int width, int height)
    {
        using var window = NarrowHost.Open(width, height, One, "script=wait=3");
        NarrowHost.Press(window, "Dialer");
        Assert.NotNull(window.Find("panel-scrim"));
        window.Window.Width = 1180;
        window.Window.Height = 760;
        window.Pump();
        Assert.Null(window.Find("panel-scrim"));
        Assert.NotNull(window.Find("sidebar"));
        Assert.NotNull(window.Find("inspector"));
        window.Window.Width = width;
        window.Window.Height = height;
        window.Pump();
        Assert.Null(window.Find("panel-scrim"));
        Assert.Null(window.Find("sidebar"));
    }

    [AvaloniaFact(DisplayName = "dials a number and starts a call from the sidebar panel")]
    public void DialsANumberAndStartsACallFromTheSidebarPanel()
    {
        using var window = NarrowHost.Open(390, 844, One, "script=wait=3");
        NarrowHost.Press(window, "Dialer");
        foreach (var key in "1003") SidebarTests.Click(window, Variants.Get(window, key.ToString()));
        Assert.Equal("1003", Assert.IsType<Avalonia.Controls.TextBox>(Variants.Get(window, "Number or SIP address")).Text);
        SidebarTests.Click(window, Variants.Get(window, "Video call"));
        Assert.Contains("1001: calling 1003 (video)", Variants.Log(window));
        // The call hands the window to the stage.
        Assert.Null(window.Find("sidebar"));
        Assert.Null(window.Find("panel-scrim"));
        Assert.Contains("1003", SidebarTests.TextsOf(window.Find("stage")!));
        SidebarTests.Click(window, Variants.Get(window, "Cancel"));
        Assert.Contains("Ready to call", SidebarTests.TextsOf(window.Find("stage")!));
    }

    [AvaloniaFact(DisplayName = "a redial from the recents of the sidebar panel closes the panel")]
    public void ARedialClosesThePanel()
    {
        using var window = NarrowHost.Open(390, 844, One, "script=wait=3,call=1003,wait-calls=1,wait=4");
        window.Launch.Observer.Actions.HangUp();
        LookHarness.PumpUntil(() => window.Launch.Observer.State.Recents.Records.Count > 0, "the hung-up call to reach the recents");
        window.Pump();
        NarrowHost.Press(window, "Dialer");
        window.Pump();
        SidebarTests.Click(window, Assert.Single(window.FindAll("recent-row")));
        Assert.Single(window.Launch.Observer.State.Call.Rows);
        Assert.Null(window.Find("sidebar"));
        Assert.Null(window.Find("panel-scrim"));
    }
}
