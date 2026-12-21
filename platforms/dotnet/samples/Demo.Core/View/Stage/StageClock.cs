namespace Demo.Core.View.Stage;

public static class StageClock
{
    public static string FormatClock(double totalSeconds) => FormatClockCore(totalSeconds);

    private static string FormatClockCore(double totalSeconds)
    {
        var s = (long)Math.Max(0, Math.Floor(totalSeconds));
        var hours = s / 3600;
        var minutes = s % 3600 / 60;
        var seconds = s % 60;
        static string Two(long n) => n < 10 ? "0" + n : n.ToString(System.Globalization.CultureInfo.InvariantCulture);
        var inv = System.Globalization.CultureInfo.InvariantCulture;
        return hours > 0
            ? hours.ToString(inv) + ":" + Two(minutes) + ":" + Two(seconds)
            : minutes.ToString(inv) + ":" + Two(seconds);
    }
}
