using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Avalonia.Media;
using Avalonia.VisualTree;
using Demo.Core.View;
using Demo.Design;
using Demo.Stage;
using Demo.Tests.Look;
using Xunit;

namespace Demo.Tests.Stage.Tiles;

// view/stage/CallTiles.tsx (e2e tiles.spec.ts). The look cases of the two-calls and merged stage are LookTests.RendersLike.
public class TilesTests
{
    private static IEnumerable<string> TextsOf(Control root) =>
        root.GetVisualDescendants().OfType<TextBlock>().Where(t => t.IsEffectivelyVisible).Select(t => t.Text ?? "");

    // describe: tiles
    [AvaloniaFact(DisplayName = "two video calls show one tile each and the focus call has the star")]
    public void TwoVideoCallsShowOneTileEachAndTheFocusCallHasTheStar()
    {
        using var window = LookHarness.Open("two-calls");
        Assert.Equal(2, window.FindAll("call-tile").Count);
        Assert.Single(window.FindAll("focus-star"));
        var first = window.FindAll("call-tile")[0];
        Assert.Contains(first.GetVisualDescendants(), c => c is Control x && AutomationProperties.GetAutomationId(x) == "focus-star" && x.IsEffectivelyVisible);
    }

    [AvaloniaFact(DisplayName = "four calls show one tile each, with avatars for held and audio tiles")]
    public void FourCallsShowAvatarsForHeldAndAudioTiles()
    {
        using var window = LookHarness.Open("merged");
        Assert.Equal(4, window.FindAll("call-tile").Count);
        Assert.Equal(2, window.FindAll("tile-avatar").Count);
        // The pictures of the first two tiles are the stand-in digits 1 and 2.
        var tiles = window.FindAll("call-tile");
        Assert.Contains("1", TextsOf(tiles[0]));
        Assert.Contains("2", TextsOf(tiles[1]));
    }

    [AvaloniaFact(DisplayName = "four calls show the Merge calls button and a Resume button for the held call")]
    public void FourCallsShowMergeAndResume()
    {
        // The TS test of tiles.spec.ts also counts the tiles and avatars; those are asserted in the test above, the buttons here.
        using var window = LookHarness.Open("merged");
        var stage = window.Find("stage")!;
        Assert.Contains("Merge calls", TextsOf(stage));
        Assert.Single(TextsOf(stage), t => t == "Resume");
    }

    [AvaloniaTheory(DisplayName = "the preview calls have their pictures from the start (the P2 deviation touches no picture)")]
    [InlineData("two-calls", 2, 2)]
    [InlineData("merged", 4, 3)]
    public void PreviewCallsHaveTheirPicturesFromTheStart(string state, int count, int videoCalls)
    {
        using var window = LookHarness.Open(state);
        var tiles = window.Launch.Observer.State.Call.Tiles;
        Assert.Equal(count, tiles.Count);
        // The video calls have a picture at once; the audio call of the merged state (the fourth) has none.
        Assert.Equal(Enumerable.Repeat(true, videoCalls).Concat(Enumerable.Repeat(false, count - videoCalls)), tiles.Select(t => t.HasPicture));
    }

    [AvaloniaFact(DisplayName = "a tile names the far end and the account, the chip and the ring of the focus call")]
    public void ATileHasItsLabelChipAndFocusRing()
    {
        using var window = LookHarness.Open("two-calls");
        var tile = window.FindAll("call-tile")[0];
        var texts = TextsOf(tile).ToList();
        Assert.Contains("Alice Moreau", texts);
        Assert.Contains("1171@127.0.0.1", texts);
        Assert.Contains("In conference", texts);
        Assert.Equal("Alice Moreau, 1171@127.0.0.1, In conference", AutomationProperties.GetName(tile));
        // 4:3 tiles, the picture height of the layout (TileLayouts).
        Assert.Equal(4.0 / 3, tile.Bounds.Width / tile.Bounds.Height, 1);
    }
}
