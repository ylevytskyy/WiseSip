using Demo.Core.Phone;
using Xunit;

namespace Demo.Core.Tests.Phone;

// New tests, written from the TS contract of ManualClock (phone/simulated.ts:37-75).
public class ManualClockTests
{
    [Fact(DisplayName = "timers run in time order, ties in creation order, and time ends at the target")]
    public void TimeOrderThenCreationOrder()
    {
        var clock = new ManualClock(1000);
        var ran = new List<string>();
        clock.SetTimeout(() => ran.Add("a300"), 300);
        clock.SetTimeout(() => ran.Add("b100"), 100);
        clock.SetTimeout(() => ran.Add("c100"), 100);
        clock.Advance(300);
        Assert.Equal(new[] { "b100", "c100", "a300" }, ran);
        Assert.Equal(1300, clock.Now());
    }

    [Fact(DisplayName = "a timer started during advance that falls due runs in the same advance")]
    public void NestedTimerRuns()
    {
        var clock = new ManualClock();
        var ran = new List<string>();
        clock.SetTimeout(() =>
        {
            ran.Add("outer@" + clock.Now());
            clock.SetTimeout(() => ran.Add("inner@" + clock.Now()), 50);
        }, 30);
        clock.Advance(100);
        Assert.Equal(new[] { "outer@30", "inner@80" }, ran);
        Assert.Equal(100, clock.Now());
    }

    [Fact(DisplayName = "a timer beyond the target stays until later")]
    public void LaterTimerStays()
    {
        var clock = new ManualClock();
        var ran = 0;
        clock.SetTimeout(() => ran++, 200);
        clock.Advance(199);
        Assert.Equal(0, ran);
        clock.Advance(1);
        Assert.Equal(1, ran);
    }

    [Fact(DisplayName = "a cleared timer never runs")]
    public void ClearedNeverRuns()
    {
        var clock = new ManualClock();
        var ran = 0;
        var handle = clock.SetTimeout(() => ran++, 10);
        clock.ClearTimeout(handle);
        clock.Advance(100);
        Assert.Equal(0, ran);
    }

    [Fact(DisplayName = "a negative delay is due now")]
    public void NegativeDelayDueNow()
    {
        var clock = new ManualClock(500);
        var ran = 0;
        clock.SetTimeout(() => ran++, -5);
        clock.Advance(0);
        Assert.Equal(1, ran);
        Assert.Equal(500, clock.Now());
    }
}
