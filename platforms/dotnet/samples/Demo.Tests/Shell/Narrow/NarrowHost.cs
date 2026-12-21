using Avalonia;
using Avalonia.Controls;
using Avalonia.VisualTree;
using Demo.Shell;
using Demo.Tests.Look;
using Demo.Tests.Sidebar;

namespace Demo.Tests.Shell.Narrow;

/// <summary>Opens the app at a window size on the frozen clock, flat, dark and English, as the Expo narrow specs open their pages.</summary>
internal static class NarrowHost
{
    public static LookWindow Open(int width, int height, params string[] tokens) => Open(true, width, height, tokens);

    /// <summary>The same, flat as the look pictures are (<paramref name="flat"/>) or glass as the app draws by default.</summary>
    public static LookWindow Open(bool flat, int width, int height, params string[] tokens)
    {
        string[] surface = flat ? ["capture=flat"] : [];
        var window = LookHarness.OpenArgs([.. tokens, "clock=" + LookStates.Clock, "theme=dark", "lang=en", .. surface], width, height);
        // The slide of a panel is cosmetic; the tests look at where it ends up.
        Shell(window).SetValue(ShellState.SlideMsProperty, 0.0);
        return window;
    }

    public static ShellView Shell(LookWindow window) => window.Window.GetVisualDescendants().OfType<ShellView>().Single();

    /// <summary>The box of a control in window coordinates (Playwright's boundingBox).</summary>
    public static Rect Box(LookWindow window, Control control) =>
        new(control.TranslatePoint(default, window.Window) ?? throw new InvalidOperationException("not under the window"), control.Bounds.Size);

    public static Rect Box(LookWindow window, string id) => Box(window, window.Find(id) ?? throw new InvalidOperationException("no control " + id));

    public static Control Toggle(LookWindow window, string name) => SidebarTests.Named(window, name);

    public static void Press(LookWindow window, string name) => SidebarTests.Click(window, Toggle(window, name));
}
