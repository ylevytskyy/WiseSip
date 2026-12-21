using Demo.Core.Kit;
using Xunit;

namespace Demo.Core.Tests.Kit;

public class StatsHistoryTests
{
    // describe: StatsHistory
    [Fact(DisplayName = "the first sample gives no rate")]
    public void FirstSampleGivesNoRate()
    {
        var h = new StatsHistory();
        h.Append(new StatsSample(new StatsSampleInit(1000) { VideoBytesSent = 50_000 }));
        Assert.Empty(h.Rates);
        Assert.Null(h.Latest);
    }

    [Fact(DisplayName = "rates are deltas over the time between samples")]
    public void RatesAreDeltas()
    {
        var h = new StatsHistory();
        h.Append(new StatsSample(new StatsSampleInit(1000) { AudioReceived = 50, FramesEncoded = 15, FramesDecoded = 14, VideoBytesSent = 100_000 }));
        h.Append(new StatsSample(new StatsSampleInit(3000) { AudioReceived = 150, FramesEncoded = 45, FramesDecoded = 40, VideoBytesSent = 325_000 }));
        var r = h.Latest!;
        Assert.NotNull(r);
        Assert.Equal(3, r.Second);
        Assert.Equal(900, r.VideoKbitOut); // 225 000 bytes in 2 s
        Assert.Equal(15, r.FpsOut);
        Assert.Equal(13, r.FpsIn);
        Assert.Equal(50, r.AudioPacketsIn);
        Assert.Equal(0, r.LossPercent);
    }

    [Fact(DisplayName = "loss is the share of the interval's expected packets")]
    public void LossIsShareOfInterval()
    {
        var h = new StatsHistory();
        h.Append(new StatsSample(new StatsSampleInit(1000) { AudioReceived = 50, AudioLost = 0 }));
        h.Append(new StatsSample(new StatsSampleInit(2000) { AudioReceived = 95, AudioLost = 5 }));
        Assert.Equal(10, h.Latest?.LossPercent);
        Assert.Equal(5, h.TotalLossPercent);
    }

    [Fact(DisplayName = "a sample that does not advance is ignored")]
    public void NonAdvancingIgnored()
    {
        var h = new StatsHistory();
        h.Append(new StatsSample(new StatsSampleInit(1000)));
        h.Append(new StatsSample(new StatsSampleInit(2000) { FramesEncoded = 15 }));
        h.Append(new StatsSample(new StatsSampleInit(2000) { FramesEncoded = 15 }));
        Assert.Single(h.Rates);
    }

    [Fact(DisplayName = "a clock that went back starts a new call")]
    public void ClockWentBack()
    {
        var h = new StatsHistory();
        h.Append(new StatsSample(new StatsSampleInit(5000) { FramesEncoded = 75 }));
        h.Append(new StatsSample(new StatsSampleInit(6000) { FramesEncoded = 90 }));
        h.Append(new StatsSample(new StatsSampleInit(1000) { FramesEncoded = 10 }));
        Assert.Empty(h.Rates);
        h.Append(new StatsSample(new StatsSampleInit(2000) { FramesEncoded = 25 }));
        Assert.Equal(15, h.Latest?.FpsOut);
    }

    [Fact(DisplayName = "a counter that went back counts as zero")]
    public void CounterWentBack()
    {
        var h = new StatsHistory();
        h.Append(new StatsSample(new StatsSampleInit(1000) { FramesDecoded = 30 }));
        h.Append(new StatsSample(new StatsSampleInit(2000) { FramesDecoded = 10 }));
        Assert.Equal(0, h.Latest?.FpsIn);
    }

    [Fact(DisplayName = "only the newest rates are kept")]
    public void OnlyNewestKept()
    {
        var h = new StatsHistory(3);
        for (var i = 1; i <= 10; i++) h.Append(new StatsSample(new StatsSampleInit(i * 1000)));
        Assert.Equal(3, h.Rates.Count);
        Assert.Equal(new double[] { 8, 9, 10 }, h.Rates.Select(r => r.Second));
    }

    // Not a Swift case: the two members the Swift tests do not reach.
    [Fact(DisplayName = "total loss is null before the first sample and zero with no packets; reset forgets everything")]
    public void TotalLossAndReset()
    {
        var h = new StatsHistory();
        Assert.Null(h.TotalLossPercent);
        h.Append(new StatsSample(new StatsSampleInit(1000)));
        Assert.Equal(0, h.TotalLossPercent);
        h.Append(new StatsSample(new StatsSampleInit(2000)));
        h.Reset();
        Assert.Empty(h.Rates);
        Assert.Null(h.TotalLossPercent);
    }
}
