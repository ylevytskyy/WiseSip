using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using Demo.Core.View;
using Demo.Design;
using Demo.Tests.Look;
using Xunit;

namespace Demo.Tests.Stage.Calls;

// view/stage/__tests__/{controlBarKeypad,localPreview,videoViews}.test.tsx, e2e/{keypad,stage}.spec.ts: the call views of the stage
// (control bar and its keypad, the You tile, the call list and its rows), reached through the real launch.
public class CallViewsTests
{
    private const string Call = "accounts=1001:test1001&clock=" + LookStates.Clock + "&theme=dark&lang=en&capture=flat&script=wait=3,call=1003,wait-calls=1";

    private static string[] Tokens(string query) => query.Split('&');

    private static LookWindow InCall() => LookHarness.OpenArgs(Tokens(Call + ",wait=2"));

    private static Control Stage(LookWindow app) => app.Find("stage") ?? throw new InvalidOperationException("no stage");

    private static IEnumerable<Control> Under(Control root) => root.GetVisualDescendants().OfType<Control>().Where(c => c.IsEffectivelyVisible);

    private static Control? Named(Control root, string name) => Under(root).FirstOrDefault(c => AutomationProperties.GetName(c) == name);

    private static Control? Id(Control root, string id) => Under(root).FirstOrDefault(c => AutomationProperties.GetAutomationId(c) == id);

    private static IReadOnlyList<string> Texts(Control root) =>
        Under(root).OfType<TextBlock>().Select(t => t.Text).Where(t => !string.IsNullOrEmpty(t)).Select(t => t!).ToList();

    private static void Click(LookWindow app, Control control)
    {
        var at = control.TranslatePoint(new Point(control.Bounds.Width / 2, control.Bounds.Height / 2), app.Window) ?? throw new InvalidOperationException("not in the window");
        app.Window.MouseDown(at, MouseButton.Left);
        app.Window.MouseUp(at, MouseButton.Left);
        app.Pump();
    }

    private static void Press(LookWindow app, string name) => Click(app, Named(Stage(app), name) ?? throw new InvalidOperationException("no button named " + name));

    /// <summary>A call on the real clock: with a frozen clock a hang-up never completes, as nothing advances the simulated phone.</summary>
    private static LookWindow InLiveCall()
    {
        var app = LookHarness.OpenArgs(["accounts=1001:test1001", "theme=dark", "lang=en", "capture=flat"]);
        LookHarness.PumpUntil(() => app.Launch.Observer.State.IsRegistered, "the account to be online");
        app.Launch.Observer.Actions.SetTarget("1003");
        app.Launch.Observer.Actions.Call(false);
        LookHarness.PumpUntil(() => ViewStates.IsCallActive(app.Launch.Observer.State.Call), "the call to be answered");
        app.Pump();
        return app;
    }

    // describe: the keypad of the control bar (Swift ControlBar keypad popover)
    [AvaloniaFact(DisplayName = "opens the keypad with Send tones on the Keypad button and closes it on a second press")]
    public void OpensAndClosesTheKeypad()
    {
        using var app = InCall();
        Assert.Null(Id(Stage(app), "keypad-panel"));
        Press(app, "Keypad");
        var panel = Id(Stage(app), "keypad-panel");
        Assert.NotNull(panel);
        Assert.Contains("Send tones", Texts(panel));
        // Native reads aria-expanded as accessibilityState.expanded; here the button carries the :expanded pseudo-class.
        Assert.Contains(":expanded", Named(Stage(app), "Keypad")!.Classes);
        Press(app, "Keypad");
        Assert.Null(Id(Stage(app), "keypad-panel"));
    }

    [AvaloniaFact(DisplayName = "sends the pressed key as a tone")]
    public void SendsTheKeyAsATone()
    {
        using var app = InCall();
        var target = app.Launch.Observer.State.Dialer.Target;
        Press(app, "Keypad");
        var key = Under(Id(Stage(app), "keypad-panel")!).First(c => AutomationProperties.GetName(c) == "5");
        Click(app, key);
        Assert.Equal("5", app.Launch.Observer.State.Dialer.SentDigits);
        Assert.Equal(target, app.Launch.Observer.State.Dialer.Target);
    }

    [AvaloniaFact(DisplayName = "shows the tones sent so far in place of Send tones")]
    public void ShowsTonesSent()
    {
        using var app = InCall();
        foreach (var key in new[] { "1", "2", "#" }) app.Launch.Observer.Actions.TypeKey(key);
        app.Pump();
        Press(app, "Keypad");
        var texts = Texts(Id(Stage(app), "keypad-panel")!);
        Assert.Contains("12#", texts);
        Assert.DoesNotContain("Send tones", texts);
    }

    [AvaloniaFact(DisplayName = "closes the keypad when the call ends, and the next call starts with it closed")]
    public void ClosesWhenTheCallEnds()
    {
        using var app = InLiveCall();
        Press(app, "Keypad");
        Assert.NotNull(Id(Stage(app), "keypad-panel"));
        app.Launch.Observer.Actions.HangUp();
        LookHarness.PumpUntil(() => ViewStates.IsCallIdle(app.Launch.Observer.State.Call), "the call to end");
        app.Pump();
        Assert.True(ViewStates.IsCallIdle(app.Launch.Observer.State.Call), string.Join("|", app.Launch.Observer.State.Call.Rows.Select(r => r.Phase + " " + r.Id)) + " " + app.Launch.Observer.State.Call.Status);
        app.Pump();
        Assert.Null(Id(Stage(app), "keypad-panel"));
        app.Launch.Observer.Actions.SetTarget("1003");
        app.Launch.Observer.Actions.Call(false);
        LookHarness.PumpUntil(() => ViewStates.IsCallActive(app.Launch.Observer.State.Call), "the second call to be answered");
        app.Pump();
        Assert.Null(Id(Stage(app), "keypad-panel"));
        Assert.NotNull(Named(Stage(app), "Keypad"));
    }

    // describe: the You tile
    [AvaloniaFact(DisplayName = "draws its test-pattern glyph with the symbol the keypad button uses, which renders on iOS")]
    public void YouTileGlyph()
    {
        using var app = LookHarness.OpenArgs(Tokens(Call + ",wait=2"));
        Assert.True(app.Launch.Observer.State.Call.SyntheticCall);
        var tile = Id(Stage(app), "local-preview") ?? throw new InvalidOperationException("no local-preview");
        var symbols = Under(tile).OfType<Icon>().Select(i => i.Symbol).ToList();
        Assert.Contains("circle.grid.3x3.fill", symbols);
        Assert.DoesNotContain("square.grid.3x3.fill", symbols);
    }

    // describe: the video views (native video is milestone 4)
    [AvaloniaFact(DisplayName = "keeps the placeholders when no views are given (the web)")]
    public void KeepsThePlaceholders()
    {
        using var app = LookHarness.Open("video-call");
        Assert.Null(Id(Stage(app), "native-remote"));
        Assert.Null(Id(Stage(app), "native-preview"));
        Assert.NotNull(Id(Stage(app), "local-preview"));
    }

    // describe: the call list rows (CallRow.tsx)
    [AvaloniaFact(DisplayName = "a call row shows the peer, the status chip and Hold and End, and Hold holds the call")]
    public void RowButtons()
    {
        using var app = LookHarness.Open("audio-call");
        var row = Id(Stage(app), "call-row") ?? throw new InvalidOperationException("no call-row");
        var texts = Texts(row);
        Assert.Contains("1003", texts);
        Assert.Contains("Private", texts);
        Assert.Contains("Hold", texts);
        Assert.Contains("End", texts);
        Click(app, Named(row, "Hold")!);
        Assert.Contains("On hold", Texts(Id(Stage(app), "call-row")!));
        Assert.Contains("Resume", Texts(Id(Stage(app), "call-row")!));
    }

    // e2e stage.spec.ts
    [AvaloniaFact(DisplayName = "a held video call shows the pause disc and a Resume button")]
    public void HeldVideoCall()
    {
        using var app = LookHarness.Open("hold");
        var texts = Texts(Stage(app));
        Assert.Contains("Resume", texts);
        Assert.Contains("On hold", texts);
    }

    // e2e keypad.spec.ts
    [AvaloniaFact(DisplayName = "the Keypad button of a running call opens the keypad, whose keys send tones")]
    public void KeypadSpec()
    {
        using var app = InCall();
        Press(app, "Keypad");
        var panel = Id(Stage(app), "keypad-panel")!;
        Assert.Contains("Send tones", Texts(panel));
        foreach (var key in new[] { "1", "2", "#" }) Click(app, Under(panel).First(c => AutomationProperties.GetName(c) == key));
        Assert.Contains("12#", Texts(Id(Stage(app), "keypad-panel")!));
        Assert.Contains(app.Window.GetVisualDescendants().OfType<TextBlock>(), t => t.Text == "sent the tone #");
        Press(app, "Keypad");
        Assert.Null(Id(Stage(app), "keypad-panel"));
    }
}
