using Xunit;
using Demo.Core.View.Inspector;

namespace Demo.Core.Tests.View.Inspector;

public class InspectorMathTests
{
    private static IReadOnlyList<IReadOnlyList<ChartPoint>> One(params (double X, double Y)[] p) =>
        [p.Select(q => new ChartPoint(q.X, q.Y)).ToList()];

    // describe: formatBytes (Foundation ByteCountFormatter, binary)
    [Fact(DisplayName = "writes 302080 bytes as 295 KB")]
    public void Kilobytes() => Assert.Equal("295 KB", InspectorMath.FormatBytes(302080));

    [Fact(DisplayName = "writes exact mebibytes without a decimal")]
    public void ExactMebibytes() => Assert.Equal("2 MB", InspectorMath.FormatBytes(2 * 1024 * 1024));

    [Fact(DisplayName = "keeps one decimal of a mebibyte")]
    public void OneDecimal() => Assert.Equal("1.5 MB", InspectorMath.FormatBytes(1.5 * 1024 * 1024));

    [Fact(DisplayName = "writes a few bytes as bytes")]
    public void Bytes() => Assert.Equal("512 bytes", InspectorMath.FormatBytes(512));

    [Fact(DisplayName = "writes one byte in the singular, zero as bytes, 1023 as bytes, 1024 as 1 KB")]
    public void SmallEdges()
    {
        Assert.Equal("1 byte", InspectorMath.FormatBytes(1));
        Assert.Equal("0 bytes", InspectorMath.FormatBytes(0));
        Assert.Equal("1023 bytes", InspectorMath.FormatBytes(1023));
        Assert.Equal("1 KB", InspectorMath.FormatBytes(1024));
    }

    [Fact(DisplayName = "moves up a unit at 1000 of the lower one and reaches GB")]
    public void UnitSteps()
    {
        Assert.Equal("999 KB", InspectorMath.FormatBytes(999 * 1024));
        Assert.Equal("1 MB", InspectorMath.FormatBytes(1000 * 1024));
        Assert.Equal("3 GB", InspectorMath.FormatBytes(3.0 * 1024 * 1024 * 1024));
    }

    // describe: chartWindow (SparkTile.window)
    [Fact(DisplayName = "spans five seconds when there is less")]
    public void SpansFive() => Assert.Equal((3d, 8d), InspectorMath.ChartWindow(One((3, 1), (4.2, 1))));

    [Fact(DisplayName = "spans the data when it is longer than five seconds")]
    public void SpansData() => Assert.Equal((0d, 29d), InspectorMath.ChartWindow(One((0, 1), (29, 1))));

    [Fact(DisplayName = "is 0 to 5 without data")]
    public void EmptyWindow()
    {
        Assert.Equal((0d, 5d), InspectorMath.ChartWindow(One()));
        Assert.Equal((0d, 5d), InspectorMath.ChartWindow([]));
    }

    // describe: chartPoints
    [Fact(DisplayName = "puts a constant positive series on the top edge")]
    public void ConstantOnTop()
    {
        var line = InspectorMath.ChartPoints(One((0, 50), (5, 50)), 100, 30)[0];
        Assert.Equal([new ChartPoint(0, 0), new ChartPoint(100, 0)], line);
    }

    [Fact(DisplayName = "puts an all-zero series in the middle")]
    public void ZeroInMiddle()
    {
        var line = InspectorMath.ChartPoints(One((0, 0), (5, 0)), 100, 30)[0];
        Assert.Equal([15d, 15d], line.Select(p => p.Y));
    }

    [Fact(DisplayName = "scales between zero at the bottom and the largest value at the top")]
    public void Scales()
    {
        var line = InspectorMath.ChartPoints(One((0, 0), (5, 10), (2.5, 5)), 100, 30)[0];
        Assert.Equal([30d, 0d, 15d], line.Select(p => p.Y));
    }

    // describe: chartBaseline
    [Fact(DisplayName = "puts the baseline at the bottom, or on the middle line of an all-zero chart")]
    public void Baseline()
    {
        Assert.Equal(30, InspectorMath.ChartBaseline(One((0, 3), (5, 4)), 30));
        Assert.Equal(15, InspectorMath.ChartBaseline(One((0, 0), (5, 0)), 30));
        Assert.Equal(15, InspectorMath.ChartBaseline(One(), 30));
    }

    // describe: monotoneSegments (Swift .monotone; hand-worked values)
    [Fact(DisplayName = "draws a straight line through collinear points with control points at the thirds")]
    public void MonotoneCollinear()
    {
        var s = InspectorMath.MonotoneSegments(One((0, 0), (30, 30), (60, 60))[0]);
        Assert.Equal(
            [new CubicSegment(new(10, 10), new(20, 20), new(30, 30)), new CubicSegment(new(40, 40), new(50, 50), new(60, 60))],
            s);
    }

    [Fact(DisplayName = "keeps a flat tangent at a turning point so the curve never overshoots")]
    public void MonotoneTurn()
    {
        var s = InspectorMath.MonotoneSegments(One((0, 0), (30, 30), (60, 0))[0]);
        Assert.Equal(new ChartPoint(20, 30), s[0].Control2);
        Assert.Equal(new ChartPoint(40, 30), s[1].Control1);
    }

    [Fact(DisplayName = "gives no segments for fewer than two points")]
    public void MonotoneShort()
    {
        Assert.Empty(InspectorMath.MonotoneSegments([]));
        Assert.Empty(InspectorMath.MonotoneSegments([new ChartPoint(1, 1)]));
    }

    [Fact(DisplayName = "keeps a flat start after a flat piece")]
    public void MonotoneAfterFlat()
    {
        // slopes 0 then 6 (30 apart, h=10): tangent[1] is 0 (first piece is flat), the last tangent is slope 6; norm 1 <= 3, unchanged
        var s = InspectorMath.MonotoneSegments(One((0, 0), (30, 0), (60, 180))[0]);
        Assert.Equal(new CubicSegment(new(10, 0), new(20, 0), new(30, 0)), s[0]);
        Assert.Equal(new CubicSegment(new(40, 0), new(50, 120), new(60, 180)), s[1]);
    }

    [Fact(DisplayName = "scales the tangents back when their norm exceeds 3 (steep rise after a gentle one)")]
    public void MonotoneNormLimit()
    {
        // points (0,0),(1,1),(2,11): slopes 1 and 10; t0=1, t1=5.5; norm sqrt(1+30.25)=5.59017 > 3,
        // so t0=3/5.59017=0.53666, t1=16.5/5.59017=2.95161 (worked by hand)
        var s = InspectorMath.MonotoneSegments(One((0, 0), (1, 1), (2, 11))[0]);
        Assert.Equal(1d / 3, s[0].Control1.X, 4);
        Assert.Equal(0.17889, s[0].Control1.Y, 4);
        Assert.Equal(2d / 3, s[0].Control2.X, 4);
        Assert.Equal(0.01613, s[0].Control2.Y, 4);
    }
}
