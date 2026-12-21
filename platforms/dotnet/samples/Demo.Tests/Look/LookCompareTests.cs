using Avalonia.Headless.XUnit;
using Avalonia.Media.Imaging;
using Xunit;

namespace Demo.Tests.Look;

/// <summary>The comparison rule of platforms/expo/verify/e2e/compare.ts, on synthetic pictures (no reference files).</summary>
public class LookCompareTests
{
    private const int Side = 100;
    private static readonly Region Whole = new(0, 0, Side, Side);
    private static readonly IReadOnlyList<Region> NoMasks = [];

    private static byte[] Flat(byte r, byte g, byte b)
    {
        var data = new byte[Side * Side * 4];
        for (var i = 0; i < data.Length; i += 4) { data[i] = r; data[i + 1] = g; data[i + 2] = b; data[i + 3] = 255; }
        return data;
    }

    private static void Block(byte[] data, int x, int y, int size, byte value)
    {
        for (var j = y; j < y + size; j++)
            for (var i = x; i < x + size; i++)
            {
                var p = (j * Side + i) * 4;
                data[p] = data[p + 1] = data[p + 2] = value;
            }
    }

    private static Bitmap Picture(byte[] data) => LookCompare.FromRgba(Side, Side, data);

    [AvaloniaFact]
    public void Equal_pictures_have_share_0_and_mean_0()
    {
        var (share, mean, _) = LookCompare.Measure(Picture(Flat(90, 120, 200)), Picture(Flat(90, 120, 200)), Whole, NoMasks);
        Assert.Equal(0, share);
        Assert.Equal(0, mean);
    }

    [AvaloniaFact]
    public void A_shift_of_20_in_every_channel_has_mean_20_and_share_0()
    {
        var (share, mean, _) = LookCompare.Measure(Picture(Flat(110, 140, 220)), Picture(Flat(90, 120, 200)), Whole, NoMasks);
        Assert.Equal(20, mean, 6);
        Assert.Equal(0, share);
    }

    [AvaloniaFact]
    public void A_black_block_on_white_of_100_pixels_is_1_percent_of_the_picture()
    {
        var white = Flat(255, 255, 255);
        var blocked = Flat(255, 255, 255);
        Block(blocked, 40, 40, 10, 0);
        var (share, mean, diff) = LookCompare.Measure(Picture(blocked), Picture(white), Whole, NoMasks);
        Assert.Equal(0.01, share, 9);
        Assert.Equal(255.0 * 100 / (Side * Side), mean, 6);
        Assert.Equal(Side, (int)diff.PixelSize.Width);
        Assert.Equal(Side, (int)diff.PixelSize.Height);
    }

    [AvaloniaFact]
    public void A_masked_difference_counts_in_neither_number()
    {
        var white = Flat(255, 255, 255);
        var blocked = Flat(255, 255, 255);
        Block(blocked, 40, 40, 10, 0);
        var (share, mean, _) = LookCompare.Measure(Picture(blocked), Picture(white), Whole, [new Region(38, 38, 14, 14)]);
        Assert.Equal(0, share);
        Assert.Equal(0, mean);
    }

    [AvaloniaFact]
    public void A_difference_outside_the_region_is_not_measured()
    {
        var white = Flat(255, 255, 255);
        var blocked = Flat(255, 255, 255);
        Block(blocked, 40, 40, 10, 0);
        var (share, mean, diff) = LookCompare.Measure(Picture(blocked), Picture(white), new Region(0, 0, 30, 30), NoMasks);
        Assert.Equal(0, share);
        Assert.Equal(0, mean);
        Assert.Equal(30, (int)diff.PixelSize.Width);
    }

    // ---- the gates ----

    [Fact]
    public void The_limits_are_those_of_compare_ts()
    {
        Assert.Equal(0.02, LookCompare.Limit);
        Assert.Equal(8, LookCompare.MeanLimit);
    }

    [Theory]
    [InlineData(0.0, 0.0, true)]
    [InlineData(0.02, 8.0, true)]          // both exactly at their limits
    [InlineData(0.0200001, 0.0, false)]    // share just over
    [InlineData(0.0, 8.0000001, false)]    // mean just over
    [InlineData(0.03, 0.0, false)]         // only the share over: a gate must not be an "or"
    [InlineData(0.0, 9.0, false)]          // only the mean over
    [InlineData(0.03, 9.0, false)]
    [InlineData(0.05, 0.0, false)]         // share over by a wide margin of a loosened limit
    [InlineData(0.0, 20.0, false)]         // a uniform shift of 20, which pixelmatch alone passes
    public void A_measurement_passes_only_when_both_numbers_are_within_their_limits(double share, double mean, bool expected)
        => Assert.Equal(expected, LookCompare.WithinLimits(share, mean));

    // ---- the regions of compare.ts ----

    [Fact]
    public void The_three_regions_are_those_of_compare_ts()
    {
        Assert.Equal(new Region(0, 0, 272, 760), LookCompare.Sidebar);
        Assert.Equal(new Region(272, 0, 620, 760), LookCompare.Stage);
        Assert.Equal(new Region(892, 0, 288, 760), LookCompare.Inspector);
    }

    // ---- the pixelmatch threshold (expected values from pixelmatch 8.0.0 itself: flat gray 128 against g differs from g = 155) ----

    [AvaloniaTheory]
    [InlineData(154, 0.0, 26.0)]
    [InlineData(155, 1.0, 27.0)]
    public void A_colour_step_counts_as_a_difference_only_over_the_threshold(int gray, double expectedShare, double expectedMean)
    {
        var (share, mean, _) = LookCompare.Measure(Picture(Flat(128, 128, 128)), Picture(Flat((byte)gray, (byte)gray, (byte)gray)), Whole, NoMasks);
        Assert.Equal(expectedShare, share);
        Assert.Equal(expectedMean, mean, 9);
    }

    // ---- anti-aliasing (the 5x5 picture was found with pixelmatch 8.0.0: includeAA true counts 1, the default counts 0) ----

    [AvaloniaFact]
    public void A_pixel_on_an_anti_aliased_edge_is_not_counted()
    {
        byte[] a = [0, 0, 44, 255, 255, 0, 0, 226, 255, 255, 0, 0, 181, 255, 255, 0, 0, 211, 255, 255, 0, 0, 189, 255, 255];
        byte[] b = [0, 0, 44, 255, 255, 0, 0, 226, 255, 255, 0, 0, 86, 255, 255, 0, 0, 211, 255, 255, 0, 0, 189, 255, 255];
        var (share, mean, _) = LookCompare.Measure(Gray(5, 5, a), Gray(5, 5, b), new Region(0, 0, 5, 5), NoMasks);
        Assert.Equal(0, share);                       // the centre pixel moved 181 -> 86 but sits on a ramp between dark and light
        Assert.Equal(95.0 / 25, mean, 9);             // the mean gate still sees it
    }

    private static Bitmap Gray(int width, int height, byte[] values)
    {
        var data = new byte[width * height * 4];
        for (var i = 0; i < values.Length; i++)
        {
            data[i * 4] = data[i * 4 + 1] = data[i * 4 + 2] = values[i];
            data[i * 4 + 3] = 255;
        }
        return LookCompare.FromRgba(width, height, data);
    }

    // ---- masks in the denominator ----

    [AvaloniaFact]
    public void Masked_pixels_leave_the_denominator_of_both_numbers()
    {
        var white = Flat(255, 255, 255);
        var blocked = Flat(255, 255, 255);
        Block(blocked, 40, 40, 10, 0);
        var (share, mean, _) = LookCompare.Measure(Picture(blocked), Picture(white), Whole, [new Region(0, 0, 100, 20)]);
        Assert.Equal(100.0 / 8000, share, 12);                  // 100 differing of 10000 - 2000 unmasked
        Assert.Equal(76500.0 / (3 * 8000), mean, 9);
    }

    // ---- regions away from the origin ----

    [AvaloniaFact]
    public void A_region_at_y_and_x_above_0_measures_those_rows_and_columns()
    {
        var white = Flat(255, 255, 255);
        var blocked = Flat(255, 255, 255);
        Block(blocked, 40, 60, 10, 0);
        var (share, mean, diff) = LookCompare.Measure(Picture(blocked), Picture(white), new Region(30, 50, 40, 30), NoMasks);
        Assert.Equal(100.0 / 1200, share, 12);
        Assert.Equal(76500.0 / (3 * 1200), mean, 9);
        Assert.Equal((40, 30), (diff.PixelSize.Width, diff.PixelSize.Height));
    }

    [AvaloniaFact]
    public void A_mask_is_placed_relative_to_a_region_away_from_the_origin()
    {
        var white = Flat(255, 255, 255);
        var blocked = Flat(255, 255, 255);
        Block(blocked, 40, 60, 10, 0);
        var (share, mean, _) = LookCompare.Measure(Picture(blocked), Picture(white), new Region(30, 50, 40, 30), [new Region(38, 58, 14, 14)]);
        Assert.Equal(0, share);
        Assert.Equal(0, mean);
    }

    // ---- per-region masks ----

    [Fact]
    public void A_mask_in_another_region_is_not_passed_on()
    {
        var inspectorMask = new Region(935, 256, 195, 13);
        Assert.Empty(LookCompare.MasksFor(LookCompare.Sidebar, [inspectorMask]));
        Assert.Empty(LookCompare.MasksFor(LookCompare.Stage, [inspectorMask]));
        Assert.Equal([inspectorMask], LookCompare.MasksFor(LookCompare.Inspector, [inspectorMask]));
    }

    [Fact]
    public void A_mask_across_two_regions_is_clipped_to_each()
    {
        var across = new Region(850, 100, 100, 20); // stage ends at x 892
        Assert.Equal([new Region(850, 100, 42, 20)], LookCompare.MasksFor(LookCompare.Stage, [across]));
        Assert.Equal([new Region(892, 100, 58, 20)], LookCompare.MasksFor(LookCompare.Inspector, [across]));
        Assert.Empty(LookCompare.MasksFor(LookCompare.Sidebar, [across]));
    }

    [AvaloniaFact]
    public void A_mask_outside_the_region_does_not_shrink_its_denominator()
    {
        var white = Flat(255, 255, 255);
        var blocked = Flat(255, 255, 255);
        Block(blocked, 10, 10, 10, 0);
        var region = new Region(0, 0, 50, 100);
        var (share, _, _) = LookCompare.Measure(Picture(blocked), Picture(white), region, LookCompare.MasksFor(region, [new Region(60, 0, 30, 100)]));
        Assert.Equal(100.0 / 5000, share, 12);                  // not 100 / (5000 - 3000)
    }
}
