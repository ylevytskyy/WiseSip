using Xunit;
using Demo.Core.View.Layout;

namespace Demo.Core.Tests.View.Layout;

public class BreakpointTests
{
    // describe: the narrow-layout breakpoint
    [Fact(DisplayName = "is three panes from 1000 pt wide")]
    public void IsThreePanesFrom1000()
    {
        Assert.Equal(1000, Breakpoint.WideMin);
        Assert.True(Breakpoint.IsWide(1000));
        Assert.True(Breakpoint.IsWide(1180));
    }

    [Fact(DisplayName = "is stage-only below 1000 pt")]
    public void IsStageOnlyBelow1000()
    {
        Assert.False(Breakpoint.IsWide(999.5));
        Assert.False(Breakpoint.IsWide(768));
        Assert.False(Breakpoint.IsWide(390));
    }

    // describe: the panel over the stage
    [Fact(DisplayName = "opens a panel when none is open")]
    public void OpensAPanelWhenNoneIsOpen()
    {
        Assert.Equal(Panel.Sidebar, Breakpoint.TogglePanel(null, Panel.Sidebar));
        Assert.Equal(Panel.Inspector, Breakpoint.TogglePanel(null, Panel.Inspector));
    }

    [Fact(DisplayName = "closes the panel whose button is pressed again")]
    public void ClosesThePanelPressedAgain()
    {
        Assert.Null(Breakpoint.TogglePanel(Panel.Sidebar, Panel.Sidebar));
        Assert.Null(Breakpoint.TogglePanel(Panel.Inspector, Panel.Inspector));
    }

    [Fact(DisplayName = "swaps to the other panel so only one is open at a time")]
    public void SwapsToTheOtherPanel()
    {
        Assert.Equal(Panel.Inspector, Breakpoint.TogglePanel(Panel.Sidebar, Panel.Inspector));
        Assert.Equal(Panel.Sidebar, Breakpoint.TogglePanel(Panel.Inspector, Panel.Sidebar));
    }

    [Fact(DisplayName = "closes the panel when the window grows past 1000")]
    public void ClosesWhenGrowsPast1000()
    {
        Assert.Null(Breakpoint.PanelAfterResize(Panel.Sidebar, 768, 1024));
    }

    [Fact(DisplayName = "closes the panel when the window shrinks below 1000")]
    public void ClosesWhenShrinksBelow1000()
    {
        Assert.Null(Breakpoint.PanelAfterResize(Panel.Inspector, 1024, 768));
    }

    [Fact(DisplayName = "keeps the panel while the width stays on one side")]
    public void KeepsThePanelOnOneSide()
    {
        Assert.Equal(Panel.Sidebar, Breakpoint.PanelAfterResize(Panel.Sidebar, 768, 390));
        Assert.Equal(Panel.Inspector, Breakpoint.PanelAfterResize(Panel.Inspector, 1000, 1180));
    }

    // describe: panelWidth
    [Fact(DisplayName = "fills a phone window")]
    public void FillsAPhoneWindow()
    {
        Assert.Equal(375, Breakpoint.PanelWidth(375, 272));
        Assert.Equal(440, Breakpoint.PanelWidth(440, 272));
    }

    [Fact(DisplayName = "keeps the fixed width past 440 pt, capped by the window")]
    public void KeepsFixedWidthCappedByWindow()
    {
        Assert.Equal(272, Breakpoint.PanelWidth(441, 272));
        Assert.Equal(272, Breakpoint.PanelWidth(466, 272));
        Assert.Equal(272, Breakpoint.PanelWidth(812, 272));
        Assert.Equal(250, Breakpoint.PanelWidth(250, 288));
    }
}
