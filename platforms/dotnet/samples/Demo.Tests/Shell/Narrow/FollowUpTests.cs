using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Avalonia.VisualTree;
using Demo.Core.Design;
using Demo.Design;
using Demo.Tests.Look;
using Demo.Tests.Sidebar;
using Xunit;

namespace Demo.Tests.Shell.Narrow;

/// <summary>The narrow follow-ups the earlier slices reported: each is a TS rule that only shows below 1000 pt (or at a phone's width).</summary>
public class FollowUpTests
{
    private const string One = "accounts=1001:test1001";
    private const string VideoCall = "script=wait=3,call=1003,wait-calls=1,wait=4";

    // describe: LocalPreview.tsx
    [AvaloniaTheory(DisplayName = "the local preview is 176 by 132 wide and 106 by 79 on a phone")]
    [InlineData(1180, 760, 176, 132)]
    [InlineData(390, 844, 106, 79)]
    public void TheLocalPreviewShrinksOnAPhone(int windowWidth, int windowHeight, int width, int height)
    {
        using var window = NarrowHost.Open(windowWidth, windowHeight, One, VideoCall);
        var box = NarrowHost.Box(window, "local-preview");
        Assert.Equal([width, height], [box.Width, box.Height]);
    }

    // describe: ControlBar.tsx
    [AvaloniaTheory(DisplayName = "the control bar buttons sit closer on a phone narrower than 380 pt so that the bar fits")]
    [InlineData(390, 844, 54, 14)]
    [InlineData(320, 640, 46, 6)]
    public void TheControlBarIsCompactBelow380(int windowWidth, int windowHeight, int button, int gap)
    {
        using var window = NarrowHost.Open(windowWidth, windowHeight, One, VideoCall);
        var mute = NarrowHost.Box(window, SidebarTests.Named(window, "Mute"));
        var video = NarrowHost.Box(window, SidebarTests.Named(window, "Stop video"));
        Assert.Equal(button, mute.Width);
        Assert.Equal(gap, video.X - mute.Right);
        Assert.True(NarrowHost.Box(window, window.Find("control-bar")!).Width <= windowWidth + 0.5);
    }

    // describe: Inspector.tsx
    [AvaloniaTheory(DisplayName = "the inspector title keeps the traffic-light room only in the three-pane window")]
    [InlineData(1180, 760, true)]
    [InlineData(390, 844, false)]
    public void TheInspectorTitleMargin(int width, int height, bool wide)
    {
        using var window = NarrowHost.Open(width, height, One, "script=wait=3");
        if (!wide) NarrowHost.Press(window, "Statistics and events");
        var title = window.Find("inspector")!.GetVisualDescendants().OfType<TextBlock>().First(t => t.Text == "Call quality");
        Assert.Equal(wide ? Tokens.TitleBarInset - 26 : 0, title.Margin.Top);
    }

    // describe: CallRow.tsx
    [AvaloniaFact(DisplayName = "a call card keeps its status and buttons on the line of the name while they fit")]
    public void ACallCardKeepsOneLineWhileItFits()
    {
        using var window = NarrowHost.Open(1180, 760, One, "script=wait=3", "preview=2");
        foreach (var row in window.FindAll("call-row"))
        {
            var card = NarrowHost.Box(window, row);
            var name = NarrowHost.Box(window, row.GetVisualDescendants().OfType<Avatar>().First());
            foreach (var button in row.GetVisualDescendants().OfType<Button>())
            {
                var b = NarrowHost.Box(window, button);
                Assert.True(b.Right <= card.Right + 0.5, $"{b} inside {card}");
                Assert.True(Math.Abs(b.Center.Y - name.Center.Y) < 1, $"button {b} on the line of the avatar {name}");
            }
        }
    }

    [AvaloniaFact(DisplayName = "a call card wraps its status and buttons to a line of their own, at the right, when the card is narrow")]
    public void ACallCardWrapsWhenNarrow()
    {
        using var window = NarrowHost.Open(390, 844, One, "script=wait=3", "preview=2");
        var rows = window.FindAll("call-row");
        Assert.NotEmpty(rows);
        foreach (var row in rows)
        {
            var card = NarrowHost.Box(window, row);
            var avatar = NarrowHost.Box(window, row.GetVisualDescendants().OfType<Avatar>().First());
            var buttons = row.GetVisualDescendants().OfType<Button>().Select(b => NarrowHost.Box(window, b)).ToList();
            Assert.NotEmpty(buttons);
            foreach (var b in buttons)
            {
                Assert.True(b.X >= card.X - 0.5 && b.Right <= card.Right + 0.5, $"button {b} inside the card {card}");
                Assert.True(b.Y >= avatar.Bottom - 0.5, $"button {b} below the avatar line {avatar}");
            }
            // The wrapped group sits at the right edge of the card (card padding 12).
            Assert.InRange(buttons.Max(b => b.Right), card.Right - 12.5, card.Right - 11.5);
        }
    }
}
