using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Avalonia.Controls.Shapes;
using Avalonia.VisualTree;
using Demo.Core.Kit;
using Demo.Design;
using Demo.Shell;
using Demo.Stage;
using Demo.Tests.Look;
using Demo.Tests.Sidebar;
using Xunit;

namespace Demo.Tests.Stage;

public class StageFrameTests
{
    private static Control StageOf(LookWindow window) => window.Find("stage") ?? throw new InvalidOperationException("no stage");

    /// <summary>A StageView of its own in a window of the given size, on the launch's model, with the narrow flag set as the shell would.</summary>
    private static (Window Host, StageView View) Host(LookWindow window, double width, double height, bool narrow)
    {
        var view = new StageView { DataContext = window.Launch.Observer };
        view.SetValue(ShellState.IsNarrowProperty, narrow);
        var host = new Window { Width = width, Height = height, Content = view };
        host.Show();
        window.Pump();
        return (host, view);
    }

    private static IEnumerable<Avatar> Avatars(Control root) => root.GetVisualDescendants().OfType<Avatar>();

    // describe: stage (stage.spec.ts)
    [AvaloniaFact(DisplayName = "an idle phone offers the Ready to call hero with five capability chips")]
    public void IdleOffersTheReadyToCallHero()
    {
        using var window = LookHarness.Open("idle");
        var texts = SidebarTests.TextsOf(StageOf(window));
        Assert.Contains("Ready to call", texts);
        foreach (var chip in new[] { "H.264 video", "G.711 audio", "Hold", "DTMF", "UDP · TCP" }) Assert.Contains(chip, texts);
    }

    [AvaloniaFact(DisplayName = "the glass look is the default and capture=flat draws without it")]
    public void GlassIsTheDefaultAndFlatDrawsWithoutIt()
    {
        var glassArgs = LookStates.Args("audio-call").Where(a => a != "capture=flat").ToList();
        using (var glass = LookHarness.OpenArgs(glassArgs))
            Assert.False(Surface.GetIsFlat(glass.Find("shell") ?? throw new InvalidOperationException("no shell")));
        using var flat = LookHarness.Open("audio-call");
        Assert.True(Surface.GetIsFlat(flat.Find("shell") ?? throw new InvalidOperationException("no shell")));
    }

    // describe: heroSize and showsCallList through the composed view
    [AvaloniaTheory(DisplayName = "the hero is full from 380 high, compact from 200 and text only below")]
    [InlineData(700, 112)]
    [InlineData(400, 64)]
    [InlineData(250, 0)]
    public void HeroSizeFollowsTheRoomOfTheCentre(int windowHeight, int avatar)
    {
        using var window = LookHarness.Open("audio-call");
        var (host, view) = Host(window, 390, windowHeight, narrow: true);
        try
        {
            var hero = Avatars(view).Where(a => a.Size > 30).Select(a => a.Size).ToList();
            Assert.Equal(avatar == 0 ? Array.Empty<double>() : new[] { (double)avatar }, hero);
        }
        finally { host.Close(); }
    }

    [AvaloniaFact(DisplayName = "the wide window always draws the full hero, whatever its height")]
    public void WideWindowDrawsTheFullHero()
    {
        using var window = LookHarness.Open("audio-call");
        var (host, view) = Host(window, 800, 300, narrow: false);
        try { Assert.Contains(Avatars(view), a => a.Size == 112); }
        finally { host.Close(); }
    }

    [AvaloniaFact(DisplayName = "the call list is drawn for one call on a wide window, not on a phone, and not without a call")]
    public void CallListFollowsShowsCallList()
    {
        using var idle = LookHarness.Open("idle");
        Assert.False(idle.Find("stage-calls")?.IsEffectivelyVisible ?? false);
        using var call = LookHarness.Open("audio-call");
        Assert.True(call.Find("stage-calls")?.IsEffectivelyVisible);
        var (host, view) = Host(call, 390, 700, narrow: true);
        try { Assert.DoesNotContain(view.GetVisualDescendants().OfType<Control>(), c => c.IsEffectivelyVisible && Avalonia.Automation.AutomationProperties.GetAutomationId(c) == "stage-calls"); }
        finally { host.Close(); }
    }

    // describe: the centre in a call
    [AvaloniaFact(DisplayName = "an audio call shows the far end as a hero with its name and the Audio call caption")]
    public void AudioCallShowsThePeerHero()
    {
        using var window = LookHarness.Open("audio-call");
        var stage = StageOf(window);
        var texts = SidebarTests.TextsOf(stage);
        Assert.Contains(new Peer("1003").Name, texts);
        Assert.Contains("Audio call", texts);
        Assert.DoesNotContain("On hold", texts);
        Assert.Contains(Avatars(stage), a => a.Size == 112);
    }

    [AvaloniaFact(DisplayName = "a held call shows the hold notice with its title and subtitle")]
    public void HeldCallShowsTheHoldNotice()
    {
        using var window = LookHarness.Open("hold");
        var texts = SidebarTests.TextsOf(StageOf(window));
        Assert.Contains("On hold", texts);
        Assert.Contains("Nothing is sent or played until you resume.", texts);
        Assert.DoesNotContain("Audio call", texts);
    }

    // describe: backdrop (Backdrop.tsx)
    [AvaloniaFact(DisplayName = "the backdrop draws two circles of 0.7 and 0.6 of the longer side")]
    public void BackdropDrawsTwoCircles()
    {
        using var window = LookHarness.Open("idle");
        var stage = StageOf(window);
        var circles = (window.Find("stage-backdrop") ?? throw new InvalidOperationException("no backdrop")).GetVisualDescendants().OfType<Ellipse>().ToList();
        Assert.Equal(2, circles.Count);
        var d = Math.Max(stage.Bounds.Width, stage.Bounds.Height);
        Assert.Equal(d * 0.7, circles[0].Bounds.Width, 0.5);
        Assert.Equal(d * 0.6, circles[1].Bounds.Width, 0.5);
        var centre = circles[0].TranslatePoint(new Point(circles[0].Bounds.Width / 2, circles[0].Bounds.Height / 2), stage)!.Value;
        Assert.Equal(stage.Bounds.Width * 0.2, centre.X, 0.5);
        Assert.Equal(stage.Bounds.Height * 0.12, centre.Y, 0.5);
    }
}
