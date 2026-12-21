using Avalonia;
using Avalonia.Controls;
using Avalonia.VisualTree;
using Demo.Core.View.Layout;
using Panel = Demo.Core.View.Layout.Panel;

namespace Demo.Shell;

/// <summary>
/// The shell's narrow-window state, inherited by every view under the <see cref="ShellView"/> (the TS NarrowContext and the panel
/// state of Shell.tsx). Read with Get*; change through <see cref="Toggle"/> and <see cref="Close"/>, which find the shell above a view.
/// </summary>
public static class ShellState
{
    /// <summary>The window is narrower than 1000: one pane (the stage) with the sidebar and the inspector as panels.</summary>
    public static readonly AttachedProperty<bool> IsNarrowProperty =
        AvaloniaProperty.RegisterAttached<ShellView, Control, bool>("IsNarrow", false, inherits: true);

    /// <summary>The panel open over the stage (narrow only), or none.</summary>
    public static readonly AttachedProperty<Panel?> OpenPanelProperty =
        AvaloniaProperty.RegisterAttached<ShellView, Control, Panel?>("OpenPanel", null, inherits: true);

    /// <summary>The duration of a panel's slide in milliseconds; 0 turns the slide off.</summary>
    public static readonly AttachedProperty<double> SlideMsProperty =
        AvaloniaProperty.RegisterAttached<ShellView, Control, double>("SlideMs", 180, inherits: true);

    public static bool GetIsNarrow(Control control) => control.GetValue(IsNarrowProperty);

    public static Panel? GetOpenPanel(Control control) => control.GetValue(OpenPanelProperty);

    public static double GetSlideMs(Control control) => control.GetValue(SlideMsProperty);

    /// <summary>Opens the panel, or closes it when it is the open one (Breakpoint.TogglePanel). Does nothing outside a shell.</summary>
    public static void Toggle(Control from, Panel panel)
    {
        if (ShellOf(from) is { } shell) shell.SetValue(OpenPanelProperty, Breakpoint.TogglePanel(shell.GetValue(OpenPanelProperty), panel));
    }

    public static void Close(Control from)
    {
        if (ShellOf(from) is { } shell) shell.SetValue(OpenPanelProperty, null);
    }

    private static ShellView? ShellOf(Control from) => from as ShellView ?? from.FindAncestorOfType<ShellView>();
}
