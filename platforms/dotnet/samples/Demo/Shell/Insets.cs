using Avalonia;
using Avalonia.Controls;
using Demo.Core.View.Layout;
using CoreInsets = Demo.Core.View.Layout.Insets;

namespace Demo.Shell;

/// <summary>
/// The room the system takes at each edge of the window (insets.tsx InsetsContext): status bar and notch, home indicator, rounded
/// corners, landscape sides. The shell sets it from the launch's <c>insets=top,right,bottom,left</c> (none without it); every view
/// below reads it, inherited.
/// </summary>
public static class SafeArea
{
    public static readonly AttachedProperty<CoreInsets> InsetsProperty =
        AvaloniaProperty.RegisterAttached<Control, Control, CoreInsets>("Insets", CoreInsets.None, inherits: true);

    public static CoreInsets GetInsets(Control control) => control.GetValue(InsetsProperty);

    public static void SetInsets(Control control, CoreInsets value) => control.SetValue(InsetsProperty, value);

    /// <summary>The insets a launch asked for (an invalid or missing insets token means none).</summary>
    public static CoreInsets FromLaunch(string search) => CoreInsets.ParseInsets(search) ?? CoreInsets.None;
}
