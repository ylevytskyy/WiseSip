using Avalonia;
using Avalonia.Controls;

namespace Demo.Stage;

/// <summary>
/// A row that wraps like <c>flexDirection: row, flexWrap: wrap, justifyContent: center</c>: every line is centred in the width,
/// not packed to the left as Avalonia's WrapPanel does. The panel is as wide as its widest line.
/// </summary>
public sealed class CenteredWrapPanel : Panel
{
    public static readonly StyledProperty<double> ItemSpacingProperty = AvaloniaProperty.Register<CenteredWrapPanel, double>(nameof(ItemSpacing));
    public static readonly StyledProperty<double> LineSpacingProperty = AvaloniaProperty.Register<CenteredWrapPanel, double>(nameof(LineSpacing));

    static CenteredWrapPanel()
    {
        AffectsMeasure<CenteredWrapPanel>(ItemSpacingProperty, LineSpacingProperty);
        AffectsArrange<CenteredWrapPanel>(ItemSpacingProperty, LineSpacingProperty);
    }

    public double ItemSpacing { get => GetValue(ItemSpacingProperty); set => SetValue(ItemSpacingProperty, value); }

    public double LineSpacing { get => GetValue(LineSpacingProperty); set => SetValue(LineSpacingProperty, value); }

    private sealed record Line(int First, int Count, double Width, double Height);

    private List<Line> Lines(double available)
    {
        var lines = new List<Line>();
        int first = 0, count = 0;
        double width = 0, height = 0;
        for (var i = 0; i < Children.Count; i++)
        {
            var size = Children[i].DesiredSize;
            var needed = count == 0 ? size.Width : width + ItemSpacing + size.Width;
            if (count > 0 && needed > available)
            {
                lines.Add(new Line(first, count, width, height));
                first = i;
                count = 0;
                width = height = 0;
                needed = size.Width;
            }
            width = needed;
            height = Math.Max(height, size.Height);
            count++;
        }
        if (count > 0) lines.Add(new Line(first, count, width, height));
        return lines;
    }

    protected override Size MeasureOverride(Size availableSize)
    {
        foreach (var child in Children) child.Measure(new Size(double.PositiveInfinity, availableSize.Height));
        var lines = Lines(availableSize.Width);
        return new Size(lines.Count == 0 ? 0 : lines.Max(l => l.Width), lines.Sum(l => l.Height) + Math.Max(0, lines.Count - 1) * LineSpacing);
    }

    protected override Size ArrangeOverride(Size finalSize)
    {
        var y = 0.0;
        foreach (var line in Lines(finalSize.Width))
        {
            var x = (finalSize.Width - line.Width) / 2;
            for (var i = line.First; i < line.First + line.Count; i++)
            {
                var size = Children[i].DesiredSize;
                Children[i].Arrange(new Rect(x, y + (line.Height - size.Height) / 2, size.Width, size.Height));
                x += size.Width + ItemSpacing;
            }
            y += line.Height + LineSpacing;
        }
        return finalSize;
    }
}
