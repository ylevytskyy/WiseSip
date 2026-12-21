using Avalonia.Headless.XUnit;
using Avalonia.Threading;
using Xunit;

namespace Demo.Tests.Look;

public class PumpTests
{
    // The headless dispatcher promotes its due timers only after it runs a job; the pumps queue a no-op each round so that timer-driven
    // UI (animations, DispatcherTimers) does not depend on what else happened to be queued.
    [AvaloniaFact(DisplayName = "PumpUntil fires a due dispatcher timer although no other job is queued")]
    public void PumpUntilFiresDueTimers()
    {
        var fired = false;
        var timer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(30) };
        timer.Tick += (_, _) => fired = true;
        timer.Start();
        try
        {
            LookHarness.PumpUntil(() => fired, "the timer to fire");
        }
        finally
        {
            timer.Stop();
        }
        Assert.True(fired);
    }
}
