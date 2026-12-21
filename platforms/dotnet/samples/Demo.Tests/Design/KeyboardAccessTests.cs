using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using Demo.Core.L10n;
using Demo.Tests.Look;
using Demo.Tests.Shell.Narrow;
using Xunit;

namespace Demo.Tests.Design;

// The pressables of the TSX are Pressable elements: on the web they are in the tab order, Enter and Space activate them and the
// browser draws its focus ring. The same holds here.
public class KeyboardAccessTests
{
    private static void Tab(LookWindow w, bool shift = false)
    {
        var mods = shift ? RawInputModifiers.Shift : RawInputModifiers.None;
        w.Window.KeyPress(Key.Tab, mods, PhysicalKey.Tab, null);
        w.Window.KeyRelease(Key.Tab, mods, PhysicalKey.Tab, null);
        w.Pump();
    }

    private static void Tap(LookWindow w, Key key, PhysicalKey physical)
    {
        w.Window.KeyPress(key, RawInputModifiers.None, physical, null);
        w.Window.KeyRelease(key, RawInputModifiers.None, physical, null);
        w.Pump();
    }

    private static Control? Focused(LookWindow w) => w.Window.FocusManager?.GetFocusedElement() as Control;

    [AvaloniaFact(DisplayName = "Tab moves the focus across the sidebar buttons in visual order")]
    public void TabWalksTheSidebar()
    {
        using var w = LookHarness.Open("idle");
        var sidebar = w.Find("sidebar")!;
        var stops = new List<(string Name, Point At)>();
        for (var i = 0; i < 40; i++)
        {
            Tab(w);
            if (Focused(w) is { } c && sidebar.IsVisualAncestorOf(c) && c is Button)
                stops.Add((AutomationProperties.GetName(c) ?? "", c.TranslatePoint(default, w.Window)!.Value));
        }
        var names = stops.Select(s => s.Name).ToList();
        foreach (var expected in new[] { "1", "2", "3", "4", "5", "6", "7", "8", "9", "*", "0", "#", Strings.T("dialerVideoCallAccessibility"), Strings.T("dialerAudioCallAccessibility") })
            Assert.Contains(expected, names);
        // Visual order: the focus goes down the column, and along a row, never back up.
        var visual = stops.OrderBy(s => Math.Round(s.At.Y)).ThenBy(s => s.At.X).Select(s => s.Name).Distinct().ToList();
        Assert.Equal(visual, names.Distinct().ToList());
    }

    [AvaloniaFact(DisplayName = "Shift+Tab moves the focus back")]
    public void ShiftTabGoesBack()
    {
        using var w = LookHarness.Open("idle");
        Tab(w);
        Tab(w);
        var second = Focused(w);
        Assert.NotNull(second);
        Tab(w);
        Assert.NotSame(second, Focused(w));
        Tab(w, shift: true);
        Assert.Same(second, Focused(w));
    }

    [AvaloniaTheory(DisplayName = "Space and Enter on a focused keypad key type it")]
    [InlineData(Key.Space, PhysicalKey.Space)]
    [InlineData(Key.Enter, PhysicalKey.Enter)]
    public void SpaceAndEnterActivateAKey(Key key, PhysicalKey physical)
    {
        using var w = LookHarness.Open("idle");
        var five = w.Find("sidebar")!.GetVisualDescendants().OfType<Button>().First(b => AutomationProperties.GetName(b) == "5");
        five.Focus(NavigationMethod.Tab);
        w.Pump();
        Assert.Same(five, Focused(w));
        Tap(w, key, physical);
        Assert.Equal("5", w.Launch.Observer.State.Dialer.Target);
    }

    [AvaloniaFact(DisplayName = "a pressable that took the focus by keyboard draws a focus ring")]
    public void KeyboardFocusDrawsARing()
    {
        using var w = LookHarness.Open("idle");
        var five = w.Find("sidebar")!.GetVisualDescendants().OfType<Button>().First(b => AutomationProperties.GetName(b) == "5");
        Assert.Null(RingOf(five));
        five.Focus(NavigationMethod.Tab);
        w.Pump();
        var ring = RingOf(five) ?? throw new InvalidOperationException("no focus ring on the focused key");
        Assert.True(ring.Bounds.Width >= 52 && ring.Bounds.Height >= 52, "the ring surrounds the 52 key");
    }

    private static Control? RingOf(Control c) =>
        Avalonia.Controls.Primitives.AdornerLayer.GetAdornerLayer(c)?.Children.OfType<Control>().FirstOrDefault(a => AutomationProperties.GetAutomationId(a) == "focus-ring");
}
