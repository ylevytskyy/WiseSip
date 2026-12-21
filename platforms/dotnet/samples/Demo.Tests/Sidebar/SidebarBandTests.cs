using Avalonia.Headless.XUnit;
using Avalonia.Media.Imaging;
using Demo.Tests.Look;
using Xunit;

namespace Demo.Tests.Sidebar;

/// <summary>The sidebar of idle.png in horizontal bands, so progress shows before the whole region passes. Numbers go to .logs/dotnet-demo/m3sb-bands.log.</summary>
public class SidebarBandTests
{
    // Window coordinates; every band spans the sidebar's 272 px and the bands tile the region (0..760).
    public static TheoryData<string, int, int> Bands() => new()
    {
        { "header", 0, 80 },
        { "accounts card", 80, 87 },
        { "source switch", 167, 36 },
        { "dialer card", 203, 353 },
        { "recents", 556, 204 },
    };

    private static string RepoRoot()
    {
        for (var dir = new DirectoryInfo(AppContext.BaseDirectory); dir != null; dir = dir.Parent)
            if (Directory.Exists(Path.Combine(dir.FullName, "specs")) && Directory.Exists(Path.Combine(dir.FullName, "platforms")))
                return dir.FullName;
        throw new DirectoryNotFoundException("repository root not found above " + AppContext.BaseDirectory);
    }

    [Trait("Category", "Look")]
    [AvaloniaTheory(DisplayName = "the whole sidebar of the idle pictures is within the gates")]
    [InlineData("idle")]
    [InlineData("idle-light")]
    [InlineData("idle-uk")]
    public void WholeSidebarIsWithinTheGates(string state)
    {
        var root = RepoRoot();
        using var window = LookHarness.Open(state);
        using var actual = window.Capture();
        using var reference = new Bitmap(Path.Combine(root, "specs", "dotnet-demo", "reference", state + ".png"));
        var (share, mean, _) = LookCompare.Measure(actual, reference, LookCompare.Sidebar, []);
        var logs = Path.Combine(root, ".logs", "dotnet-demo");
        Directory.CreateDirectory(logs);
        File.AppendAllText(Path.Combine(logs, "m3sb-bands.log"), $"whole sidebar of {state}: share {share:0.0000} mean {mean:0.00}\n");
        Assert.True(LookCompare.WithinLimits(share, mean), $"{state}: share {share:0.0000}, mean {mean:0.00}");
    }

    [Trait("Category", "Look")]
    [AvaloniaTheory(DisplayName = "the band of the sidebar of idle is within the gates")]
    [MemberData(nameof(Bands))]
    public void BandIsWithinTheGates(string band, int y, int height)
    {
        var root = RepoRoot();
        using var window = LookHarness.Open("idle");
        using var actual = window.Capture();
        using var reference = new Bitmap(Path.Combine(root, "specs", "dotnet-demo", "reference", "idle.png"));
        var region = new Region(0, y, 272, height);
        var (share, mean, diff) = LookCompare.Measure(actual, reference, region, []);
        var logs = Path.Combine(root, ".logs", "dotnet-demo");
        Directory.CreateDirectory(logs);
        diff.Save(Path.Combine(logs, "m3sb-band-" + band.Replace(' ', '-') + ".diff.png"), PngBitmapEncoderOptions.Default);
        File.AppendAllText(Path.Combine(logs, "m3sb-bands.log"), $"{band}: share {share:0.0000} mean {mean:0.00}\n");
        Assert.True(LookCompare.WithinLimits(share, mean), $"{band}: share {share:0.0000} (limit {LookCompare.Limit}), mean {mean:0.00} (limit {LookCompare.MeanLimit})");
    }
}
