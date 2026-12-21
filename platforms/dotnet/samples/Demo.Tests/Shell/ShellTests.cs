using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Avalonia.VisualTree;
using Demo.Core.Kit;
using Demo.Core.L10n;
using Demo.Core.View.Layout;
using Demo.Editor;
using Demo.Menu;
using Demo.Shell;
using Demo.Stage;
using Demo.Tests.Look;
using Panel = Demo.Core.View.Layout.Panel;
using Xunit;

namespace Demo.Tests.Shell;

public class ShellTests
{
    private static void Near(byte[] rgba, int width, int x, int y, int[] expected, int tolerance = 2)
    {
        var at = (y * width + x) * 4;
        for (var c = 0; c < 3; c++)
            Assert.True(Math.Abs(rgba[at + c] - expected[c]) <= tolerance, $"pixel ({x},{y}) channel {c}: {rgba[at + c]} vs {expected[c]}");
    }

    internal static List<string> With(IReadOnlyList<string> args, string token) =>
        [.. args.Where(a => !a.StartsWith(token[..(token.IndexOf('=') + 1)], StringComparison.Ordinal)), token];

    private static Control Pane(LookWindow w, string id) => w.Find(id) ?? throw new InvalidOperationException("no pane " + id);

    // describe: shell
    [AvaloniaFact(DisplayName = "three panes of 272, flex and 288 with 1 px hairlines in the dark palette")]
    public void ThreePanes()
    {
        using var window = LookHarness.Open("idle");
        Assert.Equal(272, Pane(window, "pane-sidebar").Bounds.Width);
        Assert.Equal(620, Pane(window, "pane-stage").Bounds.Width);
        Assert.Equal(288, Pane(window, "pane-inspector").Bounds.Width);
        using var frame = window.Capture();
        var rgba = LookCompare.ToRgba(frame, out var width, out _);
        int[] panel = [18, 19, 27], stage = [9, 10, 17], hairline = [39, 40, 47];
        Near(rgba, width, 270, 400, panel);
        Near(rgba, width, 271, 400, hairline);
        Near(rgba, width, 272, 400, stage);
        Near(rgba, width, 850, 260, stage);
        Near(rgba, width, 891, 400, stage);
        Near(rgba, width, 892, 400, hairline);
        Near(rgba, width, 893, 400, panel);
    }

    [AvaloniaFact(DisplayName = "the light theme and the language come from the address")]
    public void LightAndLanguageFromTheAddress()
    {
        using var window = LookHarness.OpenArgs(With(LookStates.Args("idle-uk"), "theme=light"));
        using var frame = window.Capture();
        var rgba = LookCompare.ToRgba(frame, out var width, out _);
        Near(rgba, width, 600, 400, [241, 243, 248], 3);
        Assert.Equal(Language.Uk, Strings.GetLanguage());
    }

    [AvaloniaFact(DisplayName = "a window switched to light at run time repaints with the light palette")]
    public void SwitchesLive()
    {
        using var window = LookHarness.Open("idle");
        window.Launch.SetTheme(ThemeChoice.Light);
        using var frame = window.Capture();
        var rgba = LookCompare.ToRgba(frame, out var width, out _);
        Near(rgba, width, 600, 400, [241, 243, 248], 3);
    }

    [AvaloniaFact(DisplayName = "hiding the sidebar and the inspector gives the stage the whole window")]
    public void PanesFollowTheWindowFlags()
    {
        using var window = LookHarness.Open("idle");
        window.Launch.Observer.Actions.ToggleSidebar();
        window.Pump();
        Assert.Null(window.Find("pane-sidebar"));
        Assert.Equal(892, Pane(window, "pane-stage").Bounds.Width);
        window.Launch.Observer.Actions.ToggleInspector();
        window.Pump();
        Assert.Equal(1180, Pane(window, "pane-stage").Bounds.Width);
        window.Launch.Observer.Actions.ToggleSidebar();
        window.Pump();
        Assert.Equal(272, Pane(window, "pane-sidebar").Bounds.Width);
    }

    // describe: narrow
    [AvaloniaFact(DisplayName = "below 1000 the shell shows the narrow layout and IsNarrow is true")]
    public void NarrowBelow1000()
    {
        using var window = LookHarness.OpenArgs(LookStates.Args("idle"), 820, 1180);
        var shell = window.Window.GetVisualDescendants().OfType<ShellView>().Single();
        Assert.True(ShellState.GetIsNarrow(shell));
        Assert.Single(window.Window.GetVisualDescendants().OfType<NarrowLayout>());
        Assert.Null(window.Find("pane-sidebar"));
        Assert.Null(window.Find("pane-stage"));
    }

    [AvaloniaFact(DisplayName = "crossing 1000 at run time switches between the wide panes and the narrow layout")]
    public void CrossingTheBreakpoint()
    {
        using var window = LookHarness.Open("idle");
        var shell = window.Window.GetVisualDescendants().OfType<ShellView>().Single();
        Assert.False(ShellState.GetIsNarrow(shell));
        window.Window.Width = 900;
        window.Pump();
        Assert.True(ShellState.GetIsNarrow(shell));
        Assert.Single(window.Window.GetVisualDescendants().OfType<NarrowLayout>());
        window.Window.Width = 1000;
        window.Pump();
        Assert.False(ShellState.GetIsNarrow(shell));
        Assert.Empty(window.Window.GetVisualDescendants().OfType<NarrowLayout>());
        Assert.Equal(272, Pane(window, "pane-sidebar").Bounds.Width);
        Assert.Equal(Breakpoint.WideMin, window.Window.Width);
    }

    [AvaloniaFact(DisplayName = "the open panel is closed when the window crosses the breakpoint")]
    public void PanelClosesWhenCrossing()
    {
        using var window = LookHarness.OpenArgs(LookStates.Args("idle"), 820, 1180);
        var shell = window.Window.GetVisualDescendants().OfType<ShellView>().Single();
        ShellState.Toggle(shell, Panel.Sidebar);
        Assert.Equal(Panel.Sidebar, ShellState.GetOpenPanel(shell));
        ShellState.Toggle(shell, Panel.Sidebar);
        Assert.Null(ShellState.GetOpenPanel(shell));
        ShellState.Toggle(shell, Panel.Inspector);
        Assert.Equal(Panel.Inspector, ShellState.GetOpenPanel(shell));
        window.Window.Width = 1180;
        window.Pump();
        Assert.Null(ShellState.GetOpenPanel(shell));
        Assert.Equal(180, ShellState.GetSlideMs(shell));
    }

    // describe: overlays
    [AvaloniaFact(DisplayName = "the incoming overlay is mounted while a call rings, the account editor while the sheet is open, the menu host always")]
    public void Overlays()
    {
        T[] Of<T>(LookWindow w) where T : Control => w.Window.GetVisualDescendants().OfType<T>().ToArray();

        using (var idle = LookHarness.Open("idle"))
        {
            Assert.Empty(Of<IncomingOverlayView>(idle));
            Assert.Empty(Of<AccountEditorView>(idle));
            Assert.Single(Of<AccountMenuHost>(idle));
        }
        using (var incoming = LookHarness.Open("incoming"))
        {
            Assert.Single(Of<IncomingOverlayView>(incoming));
            Assert.Empty(Of<AccountEditorView>(incoming));
        }
        using (var editor = LookHarness.Open("accounts-editor-en"))
        {
            Assert.Empty(Of<IncomingOverlayView>(editor));
            Assert.Single(Of<AccountEditorView>(editor));
            Assert.Single(Of<AccountMenuHost>(editor));
        }
    }

    [AvaloniaFact(DisplayName = "the views of the shell are the stubs of the owner slices")]
    public void StubsAreMounted()
    {
        using var window = LookHarness.Open("idle");
        var all = window.Window.GetVisualDescendants().ToArray();
        Assert.Single(all.OfType<Demo.Sidebar.SidebarView>());
        Assert.Single(all.OfType<StageView>());
        Assert.Single(all.OfType<Demo.Inspector.InspectorView>());
    }
}
