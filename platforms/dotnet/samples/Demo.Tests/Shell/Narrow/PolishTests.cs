using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Avalonia.VisualTree;
using Demo.Tests.Look;
using Demo.Tests.Sidebar;
using Xunit;

namespace Demo.Tests.Shell.Narrow;

public class PolishTests
{
    private const string One = "accounts=1001:test1001";
    private const string Call = "script=wait=3,call=1003,wait-calls=1,wait=2";

    /// <summary>Every box lies inside the window and inside the safe area, and inside the container when one is given.</summary>
    private static void Inside(LookWindow window, IEnumerable<Control> items, Rect outer, string what)
    {
        var list = items.ToList();
        Assert.NotEmpty(list);
        foreach (var item in list)
        {
            var b = NarrowHost.Box(window, item);
            Assert.True(b.Width > 0 && b.Height > 0, what + " is drawn");
            Assert.True(b.X >= outer.X - 0.5 && b.Y >= outer.Y - 0.5 && b.Right <= outer.Right + 0.5 && b.Bottom <= outer.Bottom + 0.5, $"{what} {b} inside {outer}");
        }
    }

    private static IEnumerable<Control> ButtonsOf(Control root) => root.GetVisualDescendants().OfType<Button>();

    // describe: phone 390x844 and 320x640
    [AvaloniaTheory(DisplayName = "a single call has no card; the header and the control bar are not clipped")]
    [InlineData(390, 844)]
    [InlineData(320, 640)]
    public void ASingleCallHasNoCardAndNothingIsClipped(int width, int height)
    {
        using var window = NarrowHost.Open(width, height, One, Call);
        var stage = window.Find("stage")!;
        Assert.Empty(window.FindAll("call-row"));
        var all = new Rect(0, 0, width, height);
        Inside(window, [window.Find("call-header")!], all, "call header");
        var bar = window.Find("control-bar")!;
        Inside(window, [bar], all, "control bar");
        Inside(window, ButtonsOf(bar), NarrowHost.Box(window, bar), "control bar button");
        Assert.NotNull(stage);
    }

    [AvaloniaTheory(DisplayName = "the idle chips wrap inside the window")]
    [InlineData(390, 844)]
    [InlineData(320, 640)]
    public void TheIdleChipsWrapInsideTheWindow(int width, int height)
    {
        using var window = NarrowHost.Open(width, height, One, "script=wait=1");
        var chips = window.Find("idle-chips")!;
        var all = new Rect(0, 0, width, height);
        Inside(window, [chips], all, "chips");
        var boxes = chips.GetVisualChildren().OfType<Control>().ToList();
        Assert.Equal(5, boxes.Count);
        Inside(window, boxes, NarrowHost.Box(window, chips), "chip");
    }

    [AvaloniaFact(DisplayName = "the idle chips of a wrapped second row are centred under the first")]
    public void TheWrappedChipRowsAreCentred()
    {
        using var window = NarrowHost.Open(320, 640, One, "script=wait=1");
        var chips = window.Find("idle-chips")!;
        var middle = NarrowHost.Box(window, chips).Center.X;
        var rows = chips.GetVisualChildren().OfType<Control>().Select(c => NarrowHost.Box(window, c)).GroupBy(b => b.Y).ToList();
        Assert.True(rows.Count >= 2, "the chips wrap into at least two rows at 320");
        foreach (var row in rows)
            Assert.InRange(((row.Min(b => b.X) + row.Max(b => b.Right)) / 2), middle - 1, middle + 1);
    }

    // describe: phone 390x844 with a panel open
    [AvaloniaFact(DisplayName = "the two top buttons work over an open inspector without force")]
    public void TheTopButtonsWorkOverAnOpenInspector()
    {
        using var window = NarrowHost.Open(390, 844, One, "script=wait=1");
        NarrowHost.Press(window, "Statistics and events");
        Assert.NotNull(window.Find("inspector"));
        var toggle = NarrowHost.Toggle(window, "Statistics and events");
        var b = NarrowHost.Box(window, toggle);
        var hit = window.Window.GetVisualsAt(b.Center, v => v is not Control { IsHitTestVisible: false }).First();
        Assert.Contains(toggle, hit.GetSelfAndVisualAncestors());
        NarrowHost.Press(window, "Dialer");
        Assert.NotNull(window.Find("sidebar"));
        Assert.Null(window.Find("inspector"));
        NarrowHost.Press(window, "Dialer");
        Assert.Null(window.Find("sidebar"));
        Assert.Null(window.Find("panel-scrim"));
    }

    // describe: safe areas (insets=top,right,bottom,left, as a notch phone reports)
    [AvaloniaFact(DisplayName = "the top bar and the control bar stay inside them")]
    public void TheTopBarAndTheControlBarStayInsideTheSafeArea()
    {
        using var window = NarrowHost.Open(390, 844, One, Call, "insets=47,0,34,0");
        var safe = new Rect(0, 47, 390, 844 - 47 - 34);
        Inside(window, [NarrowHost.Toggle(window, "Dialer"), NarrowHost.Toggle(window, "Statistics and events")], safe, "toggle");
        Inside(window, [window.Find("call-header")!], safe, "call header");
        Inside(window, [window.Find("control-bar")!], safe, "control bar");
    }

    [AvaloniaFact(DisplayName = "an open panel keeps its content out from under the home indicator and the buttons clear")]
    public void AnOpenPanelKeepsClearOfTheHomeIndicator()
    {
        using var window = NarrowHost.Open(390, 844, One, "script=wait=1", "insets=47,0,34,0");
        NarrowHost.Press(window, "Dialer");
        var panel = NarrowHost.Box(window, "panel-sidebar");
        Assert.True(panel.Y >= 47 + 28, $"panel starts at {panel.Y}");
        Assert.Equal(844, panel.Bottom);
        var sidebar = NarrowHost.Box(window, "sidebar");
        Assert.True(sidebar.Bottom <= 844 - 34 + 0.5, $"the sidebar ends at {sidebar.Bottom}, the home indicator starts at 810");
        NarrowHost.Press(window, "Statistics and events");
        Assert.NotNull(window.Find("inspector"));
    }

    // describe: the top bar over a call (topbar.spec.ts)
    [AvaloniaTheory(DisplayName = "the call capsule never overlaps the pane toggles")]
    [InlineData(390, 844)]
    [InlineData(320, 640)]
    public void TheCapsuleNeverOverlapsTheToggles(int width, int height)
    {
        using var window = NarrowHost.Open(width, height, One, Call);
        Assert.NotNull(window.Find("call-clock"));
        var capsule = NarrowHost.Box(window, "call-header");
        foreach (var name in new[] { "Dialer", "Statistics and events" })
        {
            var toggle = NarrowHost.Box(window, NarrowHost.Toggle(window, name));
            Assert.False(capsule.Intersects(toggle), $"capsule {capsule} vs toggle {toggle}");
        }
    }
}
