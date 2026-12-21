using Avalonia;
using Avalonia.Controls;
using Avalonia.Media;
using Demo.Core.View.Inspector;
using Demo.Design;

namespace Demo.Inspector;

/// <summary>
/// The chart under a figure (Sparkline.tsx Chart on the web): the first series filled with a fade and drawn solid, further ones
/// dashed. The TS draws in a 100 x 30 box stretched to the width without keeping the aspect (the strokes keep their width).
/// </summary>
public class SparkChart : Control
{
    public const double ChartHeight = 30;
    private const double BoxWidth = 100;

    public static readonly StyledProperty<IReadOnlyList<IReadOnlyList<ChartPoint>>?> SeriesProperty =
        AvaloniaProperty.Register<SparkChart, IReadOnlyList<IReadOnlyList<ChartPoint>>?>(nameof(Series));

    public static readonly StyledProperty<string> TintProperty = AvaloniaProperty.Register<SparkChart, string>(nameof(Tint), "Green");

    static SparkChart() => AffectsRender<SparkChart>(SeriesProperty, TintProperty);

    public SparkChart()
    {
        Height = ChartHeight;
        IsHitTestVisible = false;
        ActualThemeVariantChanged += (_, _) => InvalidateVisual();
    }

    /// <summary>One line per series (x = second, y = value); the first is filled.</summary>
    public IReadOnlyList<IReadOnlyList<ChartPoint>>? Series { get => GetValue(SeriesProperty); set => SetValue(SeriesProperty, value); }

    /// <summary>The palette name of the first line.</summary>
    public string Tint { get => GetValue(TintProperty); set => SetValue(TintProperty, value); }

    protected override Size MeasureOverride(Size availableSize) => new(double.IsInfinity(availableSize.Width) ? 0 : availableSize.Width, ChartHeight);

    private Color ColorOf(string name) => this.TryFindResource("Color." + name, ActualThemeVariant, out var c) && c is Color color ? color : Colors.Gray;

    public override void Render(DrawingContext context)
    {
        var series = Series;
        if (series is null || series.Count == 0 || Bounds.Width <= 0) return;
        var scale = Bounds.Width / BoxWidth;
        var drawn = InspectorMath.ChartPoints(series, BoxWidth, ChartHeight);
        var baseline = InspectorMath.ChartBaseline(series, ChartHeight);
        var tint = ColorOf(Tint);

        if (drawn[0].Count > 1)
        {
            var top = drawn[0].Min(p => p.Y);
            if (top < baseline)
            {
                var fade = new LinearGradientBrush
                {
                    StartPoint = new RelativePoint(0, top, RelativeUnit.Absolute),
                    EndPoint = new RelativePoint(0, baseline, RelativeUnit.Absolute),
                    GradientStops =
                    {
                        new GradientStop(Color.FromArgb((byte)Math.Round(0.35 * 255), tint.R, tint.G, tint.B), 0),
                        new GradientStop(Color.FromArgb(0, tint.R, tint.G, tint.B), 1),
                    },
                };
                context.DrawGeometry(fade, null, Path(drawn[0], scale, baseline));
            }
        }
        for (var i = 0; i < drawn.Count; i++)
        {
            if (drawn[i].Count < 2) continue;
            var brush = i == 0 ? new SolidColorBrush(tint) : new SolidColorBrush(ThemeTint.WithOpacity(ColorOf("Secondary"), 0.65));
            var pen = new Pen(brush, 1.5, i == 0 ? null : new DashStyle([2, 2], 0), PenLineCap.Round);
            context.DrawGeometry(null, pen, Path(drawn[i], scale, null));
        }
    }

    // The monotone path through the points; with a baseline it is closed down to it (the area under the first line).
    private static StreamGeometry Path(IReadOnlyList<ChartPoint> points, double scale, double? baseline)
    {
        var geometry = new StreamGeometry();
        using (var g = geometry.Open())
        {
            g.BeginFigure(new Point(points[0].X * scale, points[0].Y), baseline is not null);
            foreach (var s in InspectorMath.MonotoneSegments(points))
                g.CubicBezierTo(new Point(s.Control1.X * scale, s.Control1.Y), new Point(s.Control2.X * scale, s.Control2.Y), new Point(s.End.X * scale, s.End.Y));
            if (baseline is { } b)
            {
                g.LineTo(new Point(points[^1].X * scale, b));
                g.LineTo(new Point(points[0].X * scale, b));
            }
            g.EndFigure(baseline is not null);
        }
        return geometry;
    }
}
