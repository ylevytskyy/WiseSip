using Xunit;
using Demo.Core.View.Stage;

namespace Demo.Core.Tests.View.Stage;

public class ClockTests
{
    // describe: formatClock
    [Fact(DisplayName = "shows minutes and seconds under an hour")]
    public void ShowsMinutesAndSecondsUnderAnHour()
    {
        Assert.Equal("0:03", StageClock.FormatClock(3));
        Assert.Equal("12:34", StageClock.FormatClock(754));
    }

    [Fact(DisplayName = "adds hours from one hour on")]
    public void AddsHoursFromOneHourOn()
    {
        Assert.Equal("1:02:05", StageClock.FormatClock(3725));
    }
}
