using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Avalonia.Media;
using Avalonia.VisualTree;
using Demo.Core.L10n;
using Demo.Design;
using Demo.Inspector;
using Demo.Sidebar;
using Xunit;

namespace Demo.Tests.Look;

/// <summary>
/// Element-level pins of the look gate. The reference pictures are compared region by region with a share and a mean limit, so a
/// control that is 6 px shorter or a label that is paler can pass them; each pin here states the number the TSX gives (dark scheme,
/// palette.ts, tokens.ts) for one control of the idle and the audio-call state and compares the rendered control with it.
/// </summary>
public class ElementPinTests
{
    private static IEnumerable<Control> Under(Control root) => root.GetVisualDescendants().OfType<Control>().Where(c => c.IsEffectivelyVisible);

    private static Control Named(Control root, string name) =>
        Under(root).FirstOrDefault(c => AutomationProperties.GetName(c) == name) ?? throw new InvalidOperationException("no control named " + name);

    private static Control Region(LookWindow w, string id) => w.Find(id) ?? throw new InvalidOperationException("no " + id);

    /// <summary>The colour of a solid brush as (A, R, G, B).</summary>
    private static (int A, int R, int G, int B) Argb(IBrush? brush)
    {
        var color = Assert.IsAssignableFrom<ISolidColorBrush>(brush).Color;
        return (color.A, color.R, color.G, color.B);
    }

    private static void Size(Control c, double width, double height, string what) =>
        Assert.True(c.Bounds.Width == width && c.Bounds.Height == height, $"{what}: expected {width}x{height}, drawn {c.Bounds.Width}x{c.Bounds.Height}");

    // The idle state: the sidebar is 272 wide with 16 either side (layout.sidebarWidth, spacing.lg, tokens.ts:4,11), so a card is 240.
    [Trait("Category", "Look")]
    [AvaloniaFact(DisplayName = "idle: the twelve keypad keys are 52 round circles filled with the control fill")]
    public void KeypadKeys()
    {
        using var w = LookHarness.Open("idle");
        var sidebar = Region(w, "sidebar");
        foreach (var key in new[] { "1", "2", "3", "4", "5", "6", "7", "8", "9", "*", "0", "#" })
        {
            var button = Assert.IsAssignableFrom<Button>(Named(sidebar, key));
            Size(button, 52, 52, "key " + key); // Dialer.tsx:108 keySize={52}
            Assert.True(button.CornerRadius == new CornerRadius(26), "key " + key + " is a circle");
            Assert.Equal((23, 255, 255, 255), Argb(button.Background)); // palette.ts:45 controlFill white(0.09) = alpha 23
        }
    }

    [Trait("Category", "Look")]
    [AvaloniaFact(DisplayName = "idle: Video and Audio are 36 high pills, 10 apart, green filled and green at 0.16")]
    public void CallButtons()
    {
        using var w = LookHarness.Open("idle");
        var buttons = Region(w, "dial-buttons").GetVisualChildren().OfType<Button>().ToList();
        Assert.Equal(2, buttons.Count);
        // Dialer.tsx:15 flex 1, height 36, borderRadius 18; the card is 240 wide, 1 border and 9 padding each side, gap 10 (Dialer.tsx:134).
        foreach (var b in buttons)
        {
            Size(b, 105, 36, "call button");
            Assert.True(b.CornerRadius == new CornerRadius(18), "a pill");
        }
        var video = buttons[0].TranslatePoint(default, w.Window)!.Value;
        var audio = buttons[1].TranslatePoint(default, w.Window)!.Value;
        Assert.Equal(10, audio.X - (video.X + 105));
        Assert.Equal((255, 51, 204, 102), Argb(buttons[0].Background)); // palette.ts:48 green rgba(0.2,0.8,0.4)
        Assert.Equal((41, 51, 204, 102), Argb(buttons[1].Background)); // withOpacity(green, 0.16): alpha 41 (Dialer.tsx:19)
    }

    [Trait("Category", "Look")]
    [AvaloniaFact(DisplayName = "idle: the account card and the dialer card are 240 wide with radius 14, the avatar is 30")]
    public void SidebarCards()
    {
        using var w = LookHarness.Open("idle");
        var cards = Region(w, "sidebar").GetVisualDescendants().OfType<Card>().Where(c => c.Radius == 14).ToList();
        Assert.True(cards.Count >= 2, "the account card and the dialer card");
        foreach (var card in cards) Assert.Equal(240, card.Bounds.Width); // AccountCard.tsx:61, Dialer.tsx:43: radius.lg = 14 (tokens.ts:5)
        var avatar = Region(w, "sidebar").GetVisualDescendants().OfType<Avatar>().First();
        Size(avatar, 30, 30, "account avatar"); // AccountCard.tsx:68 size={30}
    }

    [Trait("Category", "Look")]
    [AvaloniaFact(DisplayName = "idle: the source switch is 239 wide with labels of the secondary ink at 0.78")]
    public void SourceSwitch()
    {
        using var w = LookHarness.Open("idle");
        var sidebar = Region(w, "sidebar");
        var frame = Assert.Single(sidebar.GetVisualDescendants().OfType<Border>(), b => b.Bounds.Width == 239);
        Assert.True(frame.Bounds.Height >= 22, "SourceSwitch.tsx:38 minHeight 22");
        // SourceSwitch.tsx:23 withOpacity(theme.secondary, 0.78): white(0.55) (palette.ts:55) times 0.78 = 0.429 = alpha 109.
        foreach (var label in new[] { Strings.T("sourceCameraAndMic"), Strings.T("sourceTestPattern") })
            Assert.Equal((109, 255, 255, 255), Argb(Assert.IsType<AppText>(Under(sidebar).First(c => c is AppText t && t.Text == label)).Foreground));
    }

    [Trait("Category", "Look")]
    [AvaloniaFact(DisplayName = "idle: the two top-bar buttons are 32 by 28")]
    public void TopBarButtons()
    {
        using var w = LookHarness.Open("idle");
        var stage = Region(w, "stage");
        foreach (var name in new[] { Strings.T("stageToggleDialerName"), Strings.T("stageToggleInspectorName") })
            Size(Named(stage, name), 32, 28, name); // TopBar.tsx:20 width 32, height 28
    }

    [Trait("Category", "Look")]
    [AvaloniaFact(DisplayName = "idle: the media card of the inspector is 260 wide with radius 12 and padding 11")]
    public void InspectorMediaCard()
    {
        using var w = LookHarness.Open("idle");
        var card = Region(w, "inspector").GetVisualDescendants().OfType<MediaCardView>().Single();
        Assert.Equal(260, card.Bounds.Width); // layout.inspectorWidth 288 less 14 padding either side (Inspector.tsx:23)
        Assert.Equal(12, card.Radius); // radius.md
        Assert.Equal(new Thickness(11), card.Padding); // QualityCards.tsx:42 spacing.md - 1
    }

    // The audio call: the control bar under the stage and the statistics of the inspector.
    [Trait("Category", "Look")]
    [AvaloniaFact(DisplayName = "audio call: the control discs are 46 round on the control fill and the end disc is 66 wide and red")]
    public void ControlDiscs()
    {
        using var w = LookHarness.Open("audio-call");
        var bar = Region(w, "control-bar");
        foreach (var name in new[] { "Mute", "Hold", "Keypad" })
        {
            var button = Named(bar, name);
            var disc = button.GetVisualDescendants().OfType<Border>().First(b => b.Child is Icon);
            Size(disc, 46, 46, name + " disc"); // ControlBar.tsx:35 width 46 (66 when wide), height 46, radius 23
            Assert.True(disc.CornerRadius == new CornerRadius(23), name + " disc is a circle");
            Assert.Equal((23, 255, 255, 255), Argb(disc.Background)); // theme.controlFill, palette.ts:45
            Assert.True(button.Bounds.Width >= 54, name + " is at least 54 wide (ControlBar.tsx:31 minWidth)");
        }
        var end = Named(bar, "End").GetVisualDescendants().OfType<Border>().First(b => b.Child is Icon);
        Size(end, 66, 46, "end disc");
        Assert.Equal((255, 255, 74, 66), Argb(end.Background)); // palette.ts:49 red rgba(1.0,0.29,0.26)
    }

    [Trait("Category", "Look")]
    [AvaloniaFact(DisplayName = "audio call: the statistics tiles are two of 126 and the counters card is 260 wide, all with radius 12")]
    public void InspectorStatistics()
    {
        using var w = LookHarness.Open("audio-call");
        var inspector = Region(w, "inspector");
        var tiles = inspector.GetVisualDescendants().OfType<SparkTile>().ToList();
        Assert.Equal(2, tiles.Count); // audio: packets in and loss (QualityCards.tsx:112,119), the video pair only on a video call
        // The row is 260 wide with a gap of spacing.sm = 8 (QualityCards.tsx:94), each tile flex 1: 126.
        foreach (var tile in tiles)
        {
            Assert.Equal(126, tile.Bounds.Width);
            Assert.Equal(12, tile.Radius);
            Assert.Equal(new Thickness(9, 7, 9, 5), tile.Padding); // Sparkline.tsx:146 paddingHorizontal 9, top sm-1, bottom xs-1
        }
        var counters = inspector.GetVisualDescendants().OfType<Card>().Where(c => c is not SparkTile && c.Bounds.Width == 260).ToList();
        Assert.NotEmpty(counters); // QualityCards.tsx:132 Card padding 9
    }
}
