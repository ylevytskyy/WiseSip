using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Demo.Core.Kit;
using Demo.Tests.Look;
using Demo.Tests.Sidebar;
using Xunit;

namespace Demo.Tests.Stage;

public class TopBarTests
{
    private static Rect In(Control stage, Control control) =>
        new(control.TranslatePoint(default, stage) ?? throw new InvalidOperationException("not under the stage"), control.Bounds.Size);

    private static (Rect Dialer, Rect Inspector, Control Stage) Toggles(LookWindow window)
    {
        var stage = window.Find("stage") ?? throw new InvalidOperationException("no stage");
        return (In(stage, SidebarTests.Named(window, "Dialer")), In(stage, SidebarTests.Named(window, "Statistics and events")), stage);
    }

    // describe: the top bar (TopBar.tsx)
    [AvaloniaFact(DisplayName = "the pane toggles sit at the corners of the stage, 32 by 28 and 14 in")]
    public void TogglesSitAtTheCorners()
    {
        using var window = LookHarness.Open("idle");
        var (dialer, inspector, stage) = Toggles(window);
        Assert.Equal(new Rect(14, 14, 32, 28), dialer);
        Assert.Equal(new Rect(stage.Bounds.Width - 14 - 32, 14, 32, 28), inspector);
    }

    [AvaloniaFact(DisplayName = "the Dialer toggle hides the sidebar and the stage toggle then leaves room for the traffic lights")]
    public void DialerToggleHidesTheSidebar()
    {
        using var window = LookHarness.Open("idle");
        SidebarTests.Click(window, SidebarTests.Named(window, "Dialer"));
        Assert.False(window.Launch.Observer.State.Window.ShowSidebar);
        var (dialer, _, _) = Toggles(window);
        Assert.Equal(14 + 68, dialer.X);
    }

    [AvaloniaFact(DisplayName = "the Statistics and events toggle hides the inspector")]
    public void InspectorToggleHidesTheInspector()
    {
        using var window = LookHarness.Open("idle");
        SidebarTests.Click(window, SidebarTests.Named(window, "Statistics and events"));
        Assert.False(window.Launch.Observer.State.Window.ShowInspector);
    }

    [AvaloniaFact(DisplayName = "the call capsule never overlaps the pane toggles at 1180x760")]
    public void CapsuleNeverOverlapsTheToggles()
    {
        using var window = LookHarness.Open("audio-call");
        var (dialer, inspector, stage) = Toggles(window);
        var capsule = In(stage, window.Find("call-header") ?? throw new InvalidOperationException("no call header"));
        Assert.True(capsule.Width > 0 && capsule.Height > 0);
        Assert.False(capsule.Intersects(dialer), $"capsule {capsule} vs dialer {dialer}");
        Assert.False(capsule.Intersects(inspector), $"capsule {capsule} vs inspector {inspector}");
    }

    [AvaloniaFact(DisplayName = "an audio call shows the peer, 0:04 and the codec chip in the capsule between the toggles")]
    public void CapsuleShowsPeerClockAndChip()
    {
        using var window = LookHarness.Open("audio-call");
        var header = window.Find("call-header") ?? throw new InvalidOperationException("no call header");
        var texts = SidebarTests.TextsOf(header);
        Assert.Contains(new Peer("1003").Name, texts);
        Assert.Contains("0:04", texts);
        Assert.Contains("G.711", texts);
        Assert.DoesNotContain("H.264 · 640×480", texts);
        Assert.Equal("0:04", ((TextBlock)(window.Find("call-clock") ?? throw new InvalidOperationException("no clock"))).Text);
    }

    [AvaloniaFact(DisplayName = "a video call adds the H.264 chip to the capsule")]
    public void VideoCallAddsTheVideoChip()
    {
        using var window = LookHarness.Open("video-call");
        var header = window.Find("call-header") ?? throw new InvalidOperationException("no call header");
        Assert.Contains("H.264 · 640×480", SidebarTests.TextsOf(header));
    }

    [AvaloniaFact(DisplayName = "an idle phone has no call capsule")]
    public void IdleHasNoCapsule()
    {
        using var window = LookHarness.Open("idle");
        Assert.Null(window.Find("call-header"));
    }
}
