using Avalonia;
using Avalonia.Controls;
using Avalonia.Automation;
using Avalonia.Controls.Templates;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Styling;

namespace Demo.Design;

/// <summary>
/// A button that gives way a little under the pointer (components.tsx PressableScale, Swift PressStyle): scale 0.93 and opacity 0.8
/// while pressed. No chrome of its own: it draws its Background, border and content only. Content stretches like a TS View.
/// </summary>
public class PressableScale : Button
{
    public PressableScale()
    {
        HorizontalContentAlignment = HorizontalAlignment.Stretch;
        VerticalContentAlignment = VerticalAlignment.Stretch;
        Padding = new Thickness(0);
        BorderThickness = new Thickness(0);
        Background = Brushes.Transparent;
        RenderTransformOrigin = RelativePoint.Center;
        // A Pressable of the TSX is in the tab order, Enter and Space press it, and the browser rings it while the keyboard has the focus.
        Focusable = true;
        FocusAdorner = new FuncTemplate<Control>(() =>
        {
            var ring = new Border { BorderThickness = new Thickness(2), CornerRadius = CornerRadius, IsHitTestVisible = false };
            AutomationProperties.SetAutomationId(ring, "focus-ring");
            ThemeTint.BindBrush(ring, Border.BorderBrushProperty, "Primary");
            return ring;
        });
        Styles.Add(new Style(x => x.OfType<PressableScale>().Class(":pressed"))
        {
            Setters =
            {
                new Setter(RenderTransformProperty, new ScaleTransform(0.93, 0.93)),
                new Setter(OpacityProperty, 0.8),
            },
        });
    }

    // The plain ContentControl template (a content presenter) instead of the Fluent button chrome.
    protected override Type StyleKeyOverride => typeof(ContentControl);
}
