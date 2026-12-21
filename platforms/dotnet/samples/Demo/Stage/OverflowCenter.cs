using Avalonia;
using Avalonia.Controls;

namespace Demo.Stage;

/// <summary>
/// A child centred at its own width even when the room is narrower: it overflows evenly on both sides, as a flex item of an
/// <c>alignItems: center</c> column does. The control bar of a phone narrower than its buttons (ControlBar.tsx) is drawn this way.
/// </summary>
public sealed class OverflowCenter : Decorator
{
    protected override Size MeasureOverride(Size availableSize)
    {
        if (Child is not { } child) return default;
        child.Measure(new Size(double.PositiveInfinity, availableSize.Height));
        return new Size(Math.Min(child.DesiredSize.Width, availableSize.Width), child.DesiredSize.Height);
    }

    protected override Size ArrangeOverride(Size finalSize)
    {
        if (Child is not { } child) return finalSize;
        var width = child.DesiredSize.Width;
        child.Arrange(new Rect((finalSize.Width - width) / 2, 0, width, finalSize.Height));
        return finalSize;
    }
}
