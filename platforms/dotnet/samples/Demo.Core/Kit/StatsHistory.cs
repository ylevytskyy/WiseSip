namespace Demo.Core.Kit;

/// <summary>Counters are JS numbers in the TS (exact up to 2^53); long here.</summary>
public sealed record StatsSampleInit(double DurationMs)
{
    public long AudioReceived { get; init; }
    public long AudioLost { get; init; }
    public long FramesEncoded { get; init; }
    public long FramesDecoded { get; init; }
    public long VideoBytesSent { get; init; }
}

/// <summary>The counters the charts are drawn from, at one moment of a call.</summary>
public sealed class StatsSample
{
    public StatsSample(StatsSampleInit init)
    {
        DurationMs = init.DurationMs;
        AudioReceived = init.AudioReceived;
        AudioLost = init.AudioLost;
        FramesEncoded = init.FramesEncoded;
        FramesDecoded = init.FramesDecoded;
        VideoBytesSent = init.VideoBytesSent;
    }

    public double DurationMs { get; }
    public long AudioReceived { get; }
    public long AudioLost { get; }
    public long FramesEncoded { get; }
    public long FramesDecoded { get; }
    public long VideoBytesSent { get; }

    /// <summary>Swift StatsSample(CallStats), taking the CallStats fields it reads as plain arguments.</summary>
    public static StatsSample FromCallStats(
        double durationMs,
        long audioRtpReceived,
        long audioRtpLost,
        long videoFramesEncoded,
        long videoFramesDecoded,
        long videoBytesSent) =>
        new(new StatsSampleInit(durationMs)
        {
            AudioReceived = audioRtpReceived,
            AudioLost = audioRtpLost,
            FramesEncoded = videoFramesEncoded,
            FramesDecoded = videoFramesDecoded,
            VideoBytesSent = videoBytesSent,
        });
}

/// <summary>What happened between two samples, per second.</summary>
public sealed record StatsRates(
    double Second,
    double VideoKbitOut,
    double FpsOut,
    double FpsIn,
    double AudioPacketsIn,
    double LossPercent);

/// <summary>Turns the running call's counters into rates, keeping the newest Capacity of them.</summary>
public sealed class StatsHistory(int capacity = 60)
{
    private readonly List<StatsRates> rates = [];
    private StatsSample? last;

    public int Capacity { get; } = capacity;

    public IReadOnlyList<StatsRates> Rates => rates;

    public StatsRates? Latest => rates.Count > 0 ? rates[^1] : null;

    /// <summary>Lost audio packets as a share of all that were due so far; null before the first sample.</summary>
    public double? TotalLossPercent
    {
        get
        {
            if (last is null) return null;
            var due = last.AudioReceived + last.AudioLost;
            return due == 0 ? 0 : (double)(last.AudioLost * 100) / due;
        }
    }

    public void Reset()
    {
        rates.Clear();
        last = null;
    }

    public void Append(StatsSample sample)
    {
        var previous = last;
        if (previous is null)
        {
            last = sample;
            return;
        }
        if (sample.DurationMs < previous.DurationMs)
        {
            // Another call's clock.
            rates.Clear();
            last = sample;
            return;
        }
        if (!(sample.DurationMs > previous.DurationMs)) return;
        var seconds = (sample.DurationMs - previous.DurationMs) / 1000;
        var received = Delta(sample.AudioReceived, previous.AudioReceived);
        var lost = Delta(sample.AudioLost, previous.AudioLost);
        rates.Add(new StatsRates(
            sample.DurationMs / 1000,
            Delta(sample.VideoBytesSent, previous.VideoBytesSent) * 8.0 / 1000 / seconds,
            Delta(sample.FramesEncoded, previous.FramesEncoded) / seconds,
            Delta(sample.FramesDecoded, previous.FramesDecoded) / seconds,
            received / seconds,
            received + lost == 0 ? 0 : (double)(lost * 100) / (received + lost)));
        if (rates.Count > Capacity) rates.RemoveRange(0, rates.Count - Capacity);
        last = sample;
    }

    private static long Delta(long now, long before) => now > before ? now - before : 0;
}
