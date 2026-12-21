using Xunit;
using Demo.Core.View.Stage;

namespace Demo.Core.Tests.View.Stage;

public class TileLayoutTests
{
    // describe: tileLayout
    [Fact(DisplayName = "puts four tiles two by two, not three and one")]
    public void PutsFourTilesTwoByTwo()
    {
        Assert.Equal(new TileLayout(2, new TileSize(260, 195)), TileLayouts.TileLayout(4, (590, 400)));
    }

    [Fact(DisplayName = "stacks two tiles in one column in a tall area")]
    public void StacksTwoTilesInOneColumn()
    {
        Assert.Equal(new TileLayout(1, new TileSize(300, 225)), TileLayouts.TileLayout(2, (300, 600)));
    }

    [Fact(DisplayName = "falls back to one pixel for an area with no room")]
    public void FallsBackToOnePixel()
    {
        Assert.Equal(new TileLayout(1, new TileSize(1, 1)), TileLayouts.TileLayout(3, (0, 0)));
    }
}
