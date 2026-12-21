using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Demo.Core.L10n;
using Demo.Tests.Shell.Narrow;
using Xunit;

namespace Demo.Tests.Sidebar;

// Sidebar.tsx:36-43: on a phone the signed-in column is taller than the panel (landscape): it scrolls.
public class SidebarScrollTests
{
    [AvaloniaFact(DisplayName = "at 844x390 the Video and Audio buttons can be scrolled into view")]
    public void LandscapeColumnScrolls()
    {
        using var w = NarrowHost.Open(844, 390, "accounts=1001:test1001", "script=wait=3");
        NarrowHost.Press(w, "Dialer");
        var keys = new[] { "dialerVideoCallAccessibility", "dialerAudioCallAccessibility" };
        var buttons = keys.Select(k => SidebarTests.Named(w, Strings.T(k))).ToList();
        Assert.All(buttons, b => Assert.True(NarrowHost.Box(w, b).Bottom > 390, "the premise: the button starts below the window"));
        for (var i = 0; i < buttons.Count; i++)
        {
            buttons[i].BringIntoView();
            w.Pump();
            var box = NarrowHost.Box(w, buttons[i]);
            Assert.True(box.Top >= 0 && box.Bottom <= 390, $"{keys[i]} is in the window after scrolling: {box.Top}..{box.Bottom}");
        }
    }
}
