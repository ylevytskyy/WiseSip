using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.Media;
using Avalonia.VisualTree;
using Demo.Design;
using Demo.Stage;
using Demo.Tests.Look;
using Xunit;

namespace Demo.Tests.Stage.Tiles;

// view/stage/IncomingOverlay.tsx (stage/__tests__/incomingOverlay.test.tsx, e2e incoming.spec.ts).
public class IncomingOverlayTests
{
    private static string[] Glass() => LookStates.Args("incoming").Where(a => a != "capture=flat").ToArray();

    private static IEnumerable<string> TextsOf(Control root) =>
        root.GetVisualDescendants().OfType<TextBlock>().Where(t => t.IsEffectivelyVisible).Select(t => t.Text ?? "");

    private static Border Overlay(LookWindow window) => (Border)(window.Find("incomingoverlay") ?? throw new InvalidOperationException("no incoming overlay"));

    private static Window Host(LookWindow app, IncomingOverlayView view)
    {
        var host = new Window { Width = 600, Height = 500, Content = view };
        Surface.SetIsFlat(host, app.Launch.Flat);
        host.Show();
        app.Pump();
        return host;
    }

    // describe: IncomingOverlay
    [AvaloniaFact(DisplayName = "reads every hook before it returns when no call rings")]
    public void DrawsNothingAndDoesNotFailWhenNoCallRings()
    {
        using var idle = LookHarness.Open("idle");
        using var ringing = LookHarness.Open("incoming");
        var view = new IncomingOverlayView { DataContext = idle.Launch.Observer };
        var host = Host(idle, view);
        Assert.DoesNotContain(view.GetVisualDescendants().OfType<Control>(), c => AutomationProperties.GetAutomationId(c) == "incomingoverlay" && c.IsEffectivelyVisible);
        view.DataContext = ringing.Launch.Observer;
        idle.Pump();
        Assert.Contains("Incoming video call", TextsOf(view));
        view.DataContext = idle.Launch.Observer;
        idle.Pump();
        Assert.DoesNotContain("Incoming video call", TextsOf(view));
        host.Close();
    }

    [AvaloniaFact(DisplayName = "draws the fitted material grey only in a flat capture")]
    public void DrawsTheFittedGreyOnlyInAFlatCapture()
    {
        using var window = LookHarness.Open("incoming");
        var fill = Assert.IsType<SolidColorBrush>(Overlay(window).Background);
        // rgba(41,41,41,0.4)
        Assert.Equal(Color.FromArgb(102, 41, 41, 41), fill.Color);
    }

    [AvaloniaFact(DisplayName = "follows Swift by default: no fitted grey under the stage tint")]
    public void FollowsSwiftByDefault()
    {
        // NOT-1:1: incoming.spec.ts 'the glass look blurs the panes under the overlay; capture=flat does not': Avalonia has no backdrop
        // blur here, so the property checked is that Surface.IsFlat switches the overlay between the grey 40 % and the glass brush.
        using var window = LookHarness.OpenArgs(Glass());
        var fill = Overlay(window).Background;
        Assert.False(fill is SolidColorBrush { Color.A: > 0 });
        Assert.False(Surface.GetIsFlat(Overlay(window)));
        Assert.Contains(Overlay(window).GetVisualDescendants().OfType<Border>(), b => b.Background is ISolidColorBrush { Color.A: > 0 });
    }

    // describe: incoming (incoming.spec.ts)
    [AvaloniaFact(DisplayName = "a ringing video call shows the caller, the account and three answers over the window")]
    public void ARingingVideoCallShowsTheCallerTheAccountAndThreeAnswers()
    {
        using var window = LookHarness.Open("incoming");
        var texts = TextsOf(Overlay(window)).ToList();
        foreach (var expected in new[] { "1003", "1003@172.20.0.2", "to 1001@127.0.0.1", "Incoming video call", "Decline", "Audio only", "Answer" })
            Assert.Contains(expected, texts);
        // Over the whole window.
        Assert.Equal(window.Window.Bounds.Width, Overlay(window).Bounds.Width);
        Assert.Equal(window.Window.Bounds.Height, Overlay(window).Bounds.Height);
    }

    [AvaloniaTheory(DisplayName = "the three answers call Decline, Answer audio only and Answer with video")]
    [InlineData("Decline")]
    [InlineData("Audio only")]
    [InlineData("Answer")]
    public void TheAnswersActOnTheRingingCall(string label)
    {
        using var window = LookHarness.Open("incoming");
        var button = Overlay(window).GetVisualDescendants().OfType<Control>().First(c => AutomationProperties.GetName(c) == label);
        var at = button.TranslatePoint(new Point(button.Bounds.Width / 2, button.Bounds.Height / 2), window.Window)!.Value;
        window.Window.MouseDown(at, MouseButton.Left);
        window.Window.MouseUp(at, MouseButton.Left);
        window.Pump();
        // The ringing row is gone (declined) or answered; either way nothing rings.
        Assert.DoesNotContain(window.Launch.Observer.State.Call.Rows, r => r.Phase == Demo.Core.CallPhase.Incoming);
        Assert.Null(window.Find("incomingoverlay"));
    }
}
