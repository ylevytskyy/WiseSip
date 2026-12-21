using System.Globalization;

namespace Demo.Core.View.Inspector;

public sealed record ChartPoint(double X, double Y);

/// <summary>One cubic Bezier piece of a monotone path: the two control points and the end; the start is the previous end.</summary>
public sealed record CubicSegment(ChartPoint Control1, ChartPoint Control2, ChartPoint End);

public static class InspectorMath
{
    // JS Math.round: halves go up.
    private static double JsRound(double v) => Math.Floor(v + 0.5);

    /// <summary>Foundation's ByteCountFormatter in binary style: whole KB, one decimal from MB on (a trailing ".0" dropped).</summary>
    public static string FormatBytes(double bytes)
    {
        if (bytes < 1024) return bytes.ToString(CultureInfo.InvariantCulture) + (bytes == 1 ? " byte" : " bytes");
        string[] units = ["KB", "MB", "GB", "TB"];
        var value = bytes / 1024;
        var unit = 0;
        while (value >= 1000 && unit < units.Length - 1)
        {
            value /= 1024;
            unit++;
        }
        var text = unit == 0 ? JsRound(value).ToString(CultureInfo.InvariantCulture) : (JsRound(value * 10) / 10).ToString(CultureInfo.InvariantCulture);
        return text + " " + units[unit];
    }

    /// <summary>The seconds a chart spans: what there is, at least five of them (Swift SparkTile.window).</summary>
    public static (double From, double To) ChartWindow(IReadOnlyList<IReadOnlyList<ChartPoint>> series)
    {
        var xs = series.SelectMany(s => s.Select(p => p.X)).ToList();
        if (xs.Count == 0) return (0, 5);
        var first = xs.Min();
        return (first, Math.Max(xs.Max(), first + 5));
    }

    private static (double Low, double High) YRange(IReadOnlyList<IReadOnlyList<ChartPoint>> series)
    {
        var ys = series.SelectMany(s => s.Select(p => p.Y)).ToList();
        return (Math.Min(0, ys.Count == 0 ? 0 : ys.Min()), Math.Max(0, ys.Count == 0 ? 0 : ys.Max()));
    }

    /// <summary>Every series in pixels of a width x height box. One y scale for all: zero at the bottom, the largest value at the top; a chart that is all zero draws on the middle line.</summary>
    public static IReadOnlyList<IReadOnlyList<ChartPoint>> ChartPoints(IReadOnlyList<IReadOnlyList<ChartPoint>> series, double width, double height)
    {
        var (from, to) = ChartWindow(series);
        var (low, high) = YRange(series);
        return series
            .Select(points => (IReadOnlyList<ChartPoint>)points
                .Select(p => new ChartPoint(
                    (p.X - from) / (to - from) * width,
                    high == low ? height / 2 : height * (1 - (p.Y - low) / (high - low))))
                .ToList())
            .ToList();
    }

    /// <summary>Where zero lies in the box: the bottom, or the middle line of a chart that is all zero (the area is drawn down to it).</summary>
    public static double ChartBaseline(IReadOnlyList<IReadOnlyList<ChartPoint>> series, double height)
    {
        var (low, high) = YRange(series);
        return low == high ? height / 2 : height;
    }

    /// <summary>A monotone cubic path through the points (Swift .monotone interpolation) as segments from the first point.</summary>
    public static IReadOnlyList<CubicSegment> MonotoneSegments(IReadOnlyList<ChartPoint> points)
    {
        var n = points.Count;
        if (n < 2) return [];
        var dx = new double[n - 1];
        var slope = new double[n - 1];
        for (var i = 0; i < n - 1; i++)
        {
            dx[i] = points[i + 1].X - points[i].X;
            slope[i] = dx[i] == 0 ? 0 : (points[i + 1].Y - points[i].Y) / dx[i];
        }
        var tangent = new double[n];
        for (var i = 0; i < n; i++)
            tangent[i] = i == 0 ? slope[0] : i == n - 1 ? slope[n - 2] : slope[i - 1] * slope[i] <= 0 ? 0 : (slope[i - 1] + slope[i]) / 2;
        for (var i = 0; i < n - 1; i++)
        {
            if (slope[i] == 0)
            {
                tangent[i] = 0;
                tangent[i + 1] = 0;
                continue;
            }
            var a = tangent[i] / slope[i];
            var b = tangent[i + 1] / slope[i];
            var norm = Math.Sqrt(a * a + b * b);
            if (norm > 3)
            {
                tangent[i] = 3 * a * slope[i] / norm;
                tangent[i + 1] = 3 * b * slope[i] / norm;
            }
        }
        var segments = new List<CubicSegment>(n - 1);
        for (var i = 0; i < n - 1; i++)
        {
            var h = dx[i] / 3;
            segments.Add(new CubicSegment(
                new ChartPoint(points[i].X + h, points[i].Y + tangent[i] * h),
                new ChartPoint(points[i + 1].X - h, points[i + 1].Y - tangent[i + 1] * h),
                points[i + 1]));
        }
        return segments;
    }
}
