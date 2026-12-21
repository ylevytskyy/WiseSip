using Xunit;
using Demo.Core.View.Stage;

namespace Demo.Core.Tests.View.Stage;

public class StageLayoutTests
{
    // describe: heroSize
    [Fact(DisplayName = "draws the full avatar from 380 pt, a compact one from 200, only text below")]
    public void HeroSizeByHeight()
    {
        Assert.Equal(HeroSize.Full, StageLayout.HeroSizeFor(500));
        Assert.Equal(HeroSize.Full, StageLayout.HeroSizeFor(380));
        Assert.Equal(HeroSize.Compact, StageLayout.HeroSizeFor(379));
        Assert.Equal(HeroSize.Compact, StageLayout.HeroSizeFor(200));
        Assert.Equal(HeroSize.Text, StageLayout.HeroSizeFor(199));
        Assert.Equal(HeroSize.Text, StageLayout.HeroSizeFor(0));
    }

    // describe: showsCallList
    [Fact(DisplayName = "hides the one-call card on a phone: the pill and the hero already carry it")]
    public void HidesOneCallOnPhone() => Assert.False(StageLayout.ShowsCallList(true, 1));

    [Fact(DisplayName = "keeps the list on a phone with two or more calls")]
    public void KeepsListWithTwoCalls()
    {
        Assert.True(StageLayout.ShowsCallList(true, 2));
        Assert.True(StageLayout.ShowsCallList(true, 3));
    }

    [Fact(DisplayName = "is unchanged on the wide layout")]
    public void WideUnchanged()
    {
        Assert.True(StageLayout.ShowsCallList(false, 1));
        Assert.True(StageLayout.ShowsCallList(false, 2));
    }

    [Fact(DisplayName = "draws nothing with no calls")]
    public void NothingWithNoCalls()
    {
        Assert.False(StageLayout.ShowsCallList(true, 0));
        Assert.False(StageLayout.ShowsCallList(false, 0));
    }
}
