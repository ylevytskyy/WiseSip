using Xunit;
using Demo.Core.View.Layout;

namespace Demo.Core.Tests.View.Layout;

public class InsetsTests
{
    // describe: parseInsets
    [Fact(DisplayName = "reads top, right, bottom, left from insets= in the address")]
    public void ReadsFourValues()
    {
        Assert.Equal(new Insets(47, 0, 34, 0), Insets.ParseInsets("?accounts=1001&insets=47,0,34,0"));
    }

    [Fact(DisplayName = "gives nothing when the key is absent or not four numbers")]
    public void GivesNothing()
    {
        Assert.Null(Insets.ParseInsets(""));
        Assert.Null(Insets.ParseInsets("?insets=47,0,34"));
        Assert.Null(Insets.ParseInsets("?insets=a,b,c,d"));
        Assert.Null(Insets.ParseInsets("?insets=-1,0,0,0"));
    }

    [Fact(DisplayName = "reads fractional values and refuses a trailing newline or a malformed fraction")]
    public void FractionsAndEdges()
    {
        Assert.Equal(new Insets(47.5, 0, 34, 0.25), Insets.ParseInsets("?insets=47.5,0,34,0.25"));
        Assert.Null(Insets.ParseInsets("?insets=1.,0,0,0"));
        Assert.Null(Insets.ParseInsets("?insets=.5,0,0,0"));
        Assert.Null(Insets.ParseInsets("?insets=1,0,0,0%0A"));
        Assert.Null(Insets.ParseInsets("?insets=,,,"));
    }

    [Fact(DisplayName = "has no insets by default")]
    public void NoneIsZero() => Assert.Equal(new Insets(0, 0, 0, 0), Insets.None);

    // describe: panelTop
    [Fact(DisplayName = "starts a panel below the two top buttons: 14 pt margin, 28 pt buttons, 8 pt gap, under the status bar")]
    public void PanelTopStartsBelowButtons()
    {
        Assert.Equal(50, Insets.PanelTop(new Insets(0, 0, 0, 0)));
        Assert.Equal(97, Insets.PanelTop(new Insets(47, 0, 34, 0)));
    }
}
