using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using Demo.Core.Phone;
using Demo.Tests.Look;
using Xunit;

namespace Demo.Tests.Stage.Calls;

// ControlBar.tsx is a React component: a render keeps the buttons it already has (same element, same press under way). The bar
// updates its buttons in place for the same reason: the call clock notifies every second, and a press that spans a tick must click.
public class ControlBarInPlaceTests
{
    private const string Audio = "accounts=1001:test1001&clock=" + LookStates.Clock + "&theme=dark&lang=en&capture=flat&script=wait=3,call-audio=1003,wait-calls=1,wait=4";

    private static LookWindow InCall() => LookHarness.OpenArgs(Audio.Split('&'));

    private static Control Button(LookWindow app, string name) =>
        (app.Find("control-bar") ?? throw new InvalidOperationException("no control bar")).GetVisualDescendants().OfType<Control>()
        .First(c => AutomationProperties.GetName(c) == name);

    private static Point Centre(LookWindow app, Control c) =>
        c.TranslatePoint(new Point(c.Bounds.Width / 2, c.Bounds.Height / 2), app.Window) ?? throw new InvalidOperationException("not in the window");

    private static ManualClock Clock(LookWindow app) => Assert.IsType<ManualClock>(app.Launch.App.Clock);

    [AvaloniaFact(DisplayName = "a press that spans a clock tick still clicks Mute")]
    public void PressAcrossATickClicks()
    {
        using var app = InCall();
        var at = Centre(app, Button(app, "Mute"));
        app.Window.MouseDown(at, MouseButton.Left);
        Clock(app).Advance(1000);
        app.Pump();
        app.Window.MouseUp(at, MouseButton.Left);
        app.Pump();
        Assert.True(app.Launch.Observer.State.Call.Muted);
    }

    // ControlBar.tsx:61,70: Hold and Keypad are disabled (opacity 0.35) until the call is answered; Mute, Video and End never are.
    [AvaloniaFact(DisplayName = "Hold and Keypad are disabled while the call rings and enabled once it is answered")]
    public void HoldAndKeypadFollowTheCall()
    {
        using var ringing = LookHarness.OpenArgs(["accounts=1001:test1001", "clock=" + LookStates.Clock, "theme=dark", "lang=en", "capture=flat", "script=wait=3,call-audio=1003"]);
        Assert.False(Demo.Core.View.ViewStates.IsCallActive(ringing.Launch.Observer.State.Call));
        Assert.NotNull(ringing.Find("control-bar"));
        foreach (var name in new[] { "Hold", "Keypad" })
        {
            var b = Button(ringing, name);
            Assert.False(b.IsEffectivelyEnabled, name + " while ringing");
            Assert.Equal(0.35, b.Opacity);
        }
        foreach (var name in new[] { "Mute", "Cancel" })
        {
            var b = Button(ringing, name);
            Assert.True(b.IsEffectivelyEnabled, name + " while ringing");
            Assert.Equal(1, b.Opacity);
        }
        using var answered = InCall();
        foreach (var name in new[] { "Hold", "Keypad", "Mute", "End" })
        {
            var b = Button(answered, name);
            Assert.True(b.IsEffectivelyEnabled, name + " in the call");
            Assert.Equal(1, b.Opacity);
        }
    }

    [AvaloniaFact(DisplayName = "a clock tick keeps the buttons of the bar")]
    public void TickKeepsTheButtons()
    {
        using var app = InCall();
        var before = new[] { "Mute", "Hold", "Keypad", "End" }.Select(n => Button(app, n)).ToList();
        Clock(app).Advance(1000);
        app.Pump();
        var after = new[] { "Mute", "Hold", "Keypad", "End" }.Select(n => Button(app, n)).ToList();
        for (var i = 0; i < before.Count; i++) Assert.Same(before[i], after[i]);
    }
}
