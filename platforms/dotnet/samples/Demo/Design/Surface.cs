using Avalonia;
using Avalonia.Controls;

namespace Demo.Design;

/// <summary>
/// Flat or glass (view/stage/surface.tsx FlatProvider). <c>capture=flat</c> draws as the in-app capture does: no glass fill or
/// outline, no blur, no shadows. The shell sets it from the launch; every view below reads it (inherited).
/// </summary>
public static class Surface
{
    public static readonly AttachedProperty<bool> IsFlatProperty =
        AvaloniaProperty.RegisterAttached<Control, Control, bool>("IsFlat", false, inherits: true);

    public static bool GetIsFlat(Control control) => control.GetValue(IsFlatProperty);

    public static void SetIsFlat(Control control, bool value) => control.SetValue(IsFlatProperty, value);
}
