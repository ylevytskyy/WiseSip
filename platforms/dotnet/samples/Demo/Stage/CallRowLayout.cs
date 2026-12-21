using Avalonia;
using Avalonia.Controls;

namespace Demo.Stage;

/// <summary>
/// The line of a call card (CallRow.tsx: row, wrap, centred, column gap 12, row gap 8): the avatar, the name block, and a right
/// group (status and buttons) pushed to the right edge with <c>marginLeft: auto</c>. When the three do not fit on one line the right
/// group wraps to a line of its own, still at the right edge. Exactly three children, in that order.
/// </summary>
public sealed class CallRowLayout : Panel
{
    private const double ColumnGap = 12, RowGap = 8;

    private bool Fits(double available) =>
        Children[0].DesiredSize.Width + ColumnGap + Children[1].DesiredSize.Width + ColumnGap + Children[2].DesiredSize.Width <= available;

    protected override Size MeasureOverride(Size availableSize)
    {
        if (Children.Count != 3) return default;
        foreach (var child in Children) child.Measure(new Size(double.PositiveInfinity, availableSize.Height));
        var (avatar, info, right) = (Children[0].DesiredSize, Children[1].DesiredSize, Children[2].DesiredSize);
        if (Fits(availableSize.Width))
            return new Size(avatar.Width + ColumnGap + info.Width + ColumnGap + right.Width, Math.Max(avatar.Height, Math.Max(info.Height, right.Height)));
        // The name block gives way on the first line; the right group has the second line to itself.
        var infoRoom = Math.Max(0, availableSize.Width - avatar.Width - ColumnGap);
        Children[1].Measure(new Size(infoRoom, availableSize.Height));
        info = Children[1].DesiredSize;
        var first = new Size(avatar.Width + ColumnGap + info.Width, Math.Max(avatar.Height, info.Height));
        return new Size(Math.Max(first.Width, right.Width), first.Height + RowGap + right.Height);
    }

    protected override Size ArrangeOverride(Size finalSize)
    {
        if (Children.Count != 3) return finalSize;
        var (avatar, info, right) = (Children[0].DesiredSize, Children[1].DesiredSize, Children[2].DesiredSize);
        if (Fits(finalSize.Width))
        {
            var line = Math.Max(avatar.Height, Math.Max(info.Height, right.Height));
            Children[0].Arrange(new Rect(0, (line - avatar.Height) / 2, avatar.Width, avatar.Height));
            Children[1].Arrange(new Rect(avatar.Width + ColumnGap, (line - info.Height) / 2, info.Width, info.Height));
            Children[2].Arrange(new Rect(finalSize.Width - right.Width, (line - right.Height) / 2, right.Width, right.Height));
            return finalSize;
        }
        var first = Math.Max(avatar.Height, info.Height);
        Children[0].Arrange(new Rect(0, (first - avatar.Height) / 2, avatar.Width, avatar.Height));
        Children[1].Arrange(new Rect(avatar.Width + ColumnGap, (first - info.Height) / 2, Math.Min(info.Width, Math.Max(0, finalSize.Width - avatar.Width - ColumnGap)), info.Height));
        Children[2].Arrange(new Rect(finalSize.Width - right.Width, first + RowGap, right.Width, right.Height));
        return finalSize;
    }
}
