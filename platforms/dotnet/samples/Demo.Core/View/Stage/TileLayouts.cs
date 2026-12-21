namespace Demo.Core.View.Stage;

public sealed record TileSize(double Width, double Height);

public sealed record TileLayout(int Columns, TileSize Tile);

public static class TileLayouts
{
    public const double TileGap = 10;
    private const double Aspect = 4.0 / 3;

    public static TileLayout TileLayout(int count, (double Width, double Height) size) 
    {
        if (count <= 0 || size.Width <= 0 || size.Height <= 0) return new TileLayout(1, new TileSize(1, 1));
        var options = Enumerable.Range(0, count).Select(i =>
        {
            var columns = i + 1;
            var rows = (int)Math.Ceiling((double)count / columns);
            var width = (size.Width - TileGap * (columns - 1)) / columns;
            var height = (size.Height - TileGap * (rows - 1)) / rows;
            return (Columns: columns, Fitted: Math.Min(width, height * Aspect), Empty: rows * columns - count);
        }).ToList();
        var biggest = options.Max(o => o.Fitted);
        // Stable ordering (like JS sort): empty places, then columns.
        var pick = options
            .Where(o => o.Fitted >= biggest * 0.9)
            .OrderBy(o => o.Empty).ThenBy(o => o.Columns)
            .First();
        return new TileLayout(
            pick.Columns,
            new TileSize(Math.Max(1, Math.Floor(pick.Fitted)), Math.Max(1, Math.Floor(pick.Fitted / Aspect))));
    }
}
