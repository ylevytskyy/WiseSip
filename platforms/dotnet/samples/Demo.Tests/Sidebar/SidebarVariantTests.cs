using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using Demo.Core.L10n;
using Demo.Core.View;
using Demo.Tests.Look;
using Xunit;

namespace Demo.Tests.Sidebar;

/// <summary>Launches and gestures shared by the sidebar variant tests.</summary>
internal static class Variants
{
    private static readonly string[] Plain = ["theme=dark", "lang=en", "capture=flat"];

    /// <summary>A launch on the frozen clock with the given account, profile and script tokens.</summary>
    public static LookWindow Open(params string[] tokens) => LookHarness.OpenArgs([.. tokens, "clock=" + LookStates.Clock, .. Plain]);

    /// <summary>A launch on the real clock (registering takes real time there, so the form stays busy).</summary>
    public static LookWindow OpenLive(params string[] tokens) => LookHarness.OpenArgs([.. tokens, .. Plain]);

    public static Control? Find(LookWindow window, string name) =>
        window.Window.GetVisualDescendants().OfType<Control>().FirstOrDefault(c => Avalonia.Automation.AutomationProperties.GetName(c) == name && c.IsEffectivelyVisible);

    public static Control Get(LookWindow window, string name) => Find(window, name) ?? throw new InvalidOperationException("no visible control named " + name);

    /// <summary>Focuses the box with a click, replaces its text through text input, as a person typing over it.</summary>
    public static void Type(LookWindow window, string name, string text)
    {
        var box = Assert.IsType<TextBox>(Get(window, name));
        SidebarTests.Click(window, box);
        box.SelectAll();
        window.Window.KeyTextInput(text);
        window.Pump();
    }

    public static void Return(LookWindow window)
    {
        window.Window.KeyPressQwerty(PhysicalKey.Enter, RawInputModifiers.None);
        window.Window.KeyReleaseQwerty(PhysicalKey.Enter, RawInputModifiers.None);
        window.Pump();
    }

    public static string Log(LookWindow window) => string.Join("\n", window.Launch.Observer.State.Log.Select(e => e.Text));
}

public class SidebarVariantTests
{
    // describe: sidebar
    [AvaloniaFact(DisplayName = "a second account adds the Call from picker")]
    public void SecondAccountAddsCallFrom()
    {
        using var window = LookHarness.Open("accounts-main");
        var texts = SidebarTests.TextsOf(window.Find("sidebar")!);
        Assert.Contains("Call from", texts);
        Assert.Contains("1003@127.0.0.1", texts);
        Assert.Contains("1001@127.0.0.1", texts);
    }

    // describe: sidebar variants (Sidebar.tsx, Dialer.tsx, Recents.tsx)
    [AvaloniaFact(DisplayName = "one account shows no Call from picker")]
    public void OneAccountShowsNoPicker()
    {
        using var window = LookHarness.Open("idle");
        Assert.DoesNotContain("Call from", SidebarTests.TextsOf(window.Find("sidebar")!));
        Assert.Null(Variants.Find(window, "Call from"));
    }

    [AvaloniaFact(DisplayName = "an active call shows Keys send tones, then the digits sent")]
    public void ActiveCallShowsTonesLine()
    {
        using var window = LookHarness.Open("audio-call");
        var line = Assert.IsAssignableFrom<TextBlock>(window.Find("dialer-tones"));
        Assert.Equal(Strings.T("dialerKeysSendTones"), line.Text);
        Assert.Null(Variants.Find(window, Strings.T("dialerTargetPlaceholder")));
        SidebarTests.Click(window, SidebarTests.Named(window, "5"));
        Assert.Equal("5", window.Launch.Observer.State.Dialer.SentDigits);
        Assert.Equal("5", line.Text);
    }

    [AvaloniaFact(DisplayName = "the sign-in card replaces the column while nothing is registered, with the footer note")]
    public void SignInCardReplacesTheColumn()
    {
        using var window = Variants.Open("script=wait=1");
        var texts = SidebarTests.TextsOf(window.Find("sidebar")!);
        Assert.Contains(Strings.T("signInTitle"), texts);
        Assert.Contains(Strings.T("sidebarFooterNote"), texts);
        Assert.DoesNotContain(Strings.T("accountsTitle"), texts);
    }

    [AvaloniaFact(DisplayName = "the recents list a finished call with its outcome and time, and a press redials it")]
    public void RecentsListAndRedial()
    {
        using var window = Variants.Open("accounts=1001:test1001", "script=wait=3,call=1003,wait-calls=1,wait=4");
        window.Launch.Observer.Actions.HangUp();
        LookHarness.PumpUntil(() => window.Launch.Observer.State.Recents.Records.Count > 0, "the hung-up call to reach the recents");
        window.Pump();
        var state = window.Launch.Observer.State;
        var record = Assert.Single(state.Recents.Records);
        Assert.Empty(state.Call.Rows);
        var rows = window.FindAll("recent-row");
        var row = Assert.Single(rows);
        var texts = SidebarTests.TextsOf(row);
        Assert.Contains("1003", texts);
        Assert.Contains(texts, t => t.EndsWith(" · " + record.Time, StringComparison.Ordinal));
        SidebarTests.Click(window, row);
        Assert.Single(window.Launch.Observer.State.Call.Rows);
        Assert.Contains("1001: calling 1003 (video)", Variants.Log(window));
    }
}
