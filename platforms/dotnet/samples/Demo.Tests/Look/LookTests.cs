using System.Text.Json;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Media;
using Avalonia.Media.Fonts;
using Avalonia.Media.Imaging;
using Avalonia.Threading;
using Xunit;

namespace Demo.Tests.Look;

/// <summary>
/// Headless Skia renders of <see cref="MainWindow"/> at 1180x760, compared region by region with the reference pictures
/// (specs/dotnet-demo/reference/&lt;state&gt;.png, masks in masks.json), as platforms/expo/verify compares the web build.
/// </summary>
public class LookTests
{
    private const int WindowWidth = 1180;
    private const int WindowHeight = 760;

    private static readonly (string Name, Region Region)[] Regions =
    [
        ("sidebar", LookCompare.Sidebar),
        ("stage", LookCompare.Stage),
        ("inspector", LookCompare.Inspector),
    ];

    private static string RepoRoot()
    {
        for (var dir = new DirectoryInfo(AppContext.BaseDirectory); dir != null; dir = dir.Parent)
            if (Directory.Exists(Path.Combine(dir.FullName, "specs")) && Directory.Exists(Path.Combine(dir.FullName, "platforms")))
                return dir.FullName;
        throw new DirectoryNotFoundException("repository root (a folder with specs/ and platforms/) not found above " + AppContext.BaseDirectory);
    }

    private static string ReferenceDir() => Path.Combine(RepoRoot(), "specs", "dotnet-demo", "reference");

    private static IReadOnlyList<Region> MasksOf(string state)
    {
        var path = Path.Combine(ReferenceDir(), "masks.json");
        Assert.True(File.Exists(path), $"masks of the reference pictures missing: {path} (capture them: CAPTURE_DOTNET_REFS=1 in platforms/expo/verify, spec e2e/dotnet-references.spec.ts)");
        var all = JsonSerializer.Deserialize<Dictionary<string, List<Region>>>(File.ReadAllText(path), new JsonSerializerOptions { PropertyNameCaseInsensitive = true })
                  ?? throw new InvalidDataException(path + " is empty");
        Assert.True(all.ContainsKey(state), $"{path} has no masks entry for the state '{state}'");
        return all[state];
    }

    public static TheoryData<string, string> Cases()
    {
        var data = new TheoryData<string, string>();
        foreach (var state in LookStates.Names)
            foreach (var (name, _) in Regions) data.Add(state, name);
        return data;
    }

    // One case per (state, region): 12 states x 3 regions. A case is green when its own region is within the limits.
    [Trait("Category", "Look")]
    [AvaloniaTheory]
    [MemberData(nameof(Cases))]
    public void RendersLike(string state, string region)
    {
        var referencePath = Path.Combine(ReferenceDir(), state + ".png");
        Assert.True(File.Exists(referencePath), $"reference picture missing: {referencePath} (capture it: CAPTURE_DOTNET_REFS=1 in platforms/expo/verify, spec e2e/dotnet-references.spec.ts)");
        var masks = MasksOf(state);
        var target = Regions.Single(r => r.Name == region).Region;

        using var window = LookHarness.Open(state);
        using var actual = window.Capture();
        using var reference = new Bitmap(referencePath);
        Assert.Equal((WindowWidth, WindowHeight), (actual.PixelSize.Width, actual.PixelSize.Height));
        Assert.Equal((WindowWidth, WindowHeight), (reference.PixelSize.Width, reference.PixelSize.Height));

        var logs = Path.Combine(RepoRoot(), ".logs", "dotnet-demo");
        Directory.CreateDirectory(logs);
        // Masks are in window coordinates; the region gets only the masks that touch it, clipped to it (the Expo specs pass per-region masks).
        var (share, mean, diff) = LookCompare.Measure(actual, reference, target, LookCompare.MasksFor(target, masks));
        Crop(actual, target).Save(Path.Combine(logs, $"{state}.{region}.actual.png"), PngBitmapEncoderOptions.Default);
        diff.Save(Path.Combine(logs, $"{state}.{region}.diff.png"), PngBitmapEncoderOptions.Default);
        Assert.True(LookCompare.WithinLimits(share, mean),
            $"{state}.{region}: share {share:0.0000} (limit {LookCompare.Limit}), mean {mean:0.00} (limit {LookCompare.MeanLimit})");
    }

    private static Bitmap Crop(Bitmap source, Region region)
    {
        var pixels = LookCompare.ToRgba(source, out var width, out _);
        var data = new byte[region.Width * region.Height * 4];
        for (var y = 0; y < region.Height; y++)
            Buffer.BlockCopy(pixels, ((region.Y + y) * width + region.X) * 4, data, y * region.Width * 4, region.Width * 4);
        return LookCompare.FromRgba(region.Width, region.Height, data);
    }

    [AvaloniaFact]
    public void On_macOS_the_default_font_is_the_SF_system_font()
    {
        if (!OperatingSystem.IsMacOS()) return; // Windows keeps the platform default.

        var text = new TextBlock { Text = "Hamburgefonstiv 0123" };
        var window = new Window { Width = 300, Height = 100, Content = text };
        window.Show();
        Dispatcher.UIThread.RunJobs();
        var typeface = new Typeface(text.FontFamily, text.FontStyle, text.FontWeight, text.FontStretch);
        Assert.True(FontManager.Current.TryGetGlyphTypeface(typeface, out var resolved), "no glyph typeface for the TextBlock's font");
        window.Close();

        // The system font is the file /System/Library/Fonts/SFNS.ttf (read at run time, never copied): load it on its own and
        // compare, so a fallback to another family cannot pass. Its family name is "System Font"; "SF Pro" is a separately installed font.
        const string key = "fonts:sfns-check";
        var collection = new EmbeddedFontCollection(new Uri(key), new Uri("file:///System/Library/Fonts/SFNS.ttf"));
        FontManager.Current.AddFontCollection(collection);
        Assert.True(FontManager.Current.TryGetGlyphTypeface(new Typeface(new FontFamily(new Uri(key), "System Font")), out var file), "SFNS.ttf did not load");

        Assert.Equal("System Font", resolved.FamilyName);
        Assert.Equal(file.FamilyName, resolved.FamilyName);
        Assert.Equal((file.Metrics.Ascent, file.Metrics.Descent, file.Metrics.DesignEmHeight),
                     (resolved.Metrics.Ascent, resolved.Metrics.Descent, resolved.Metrics.DesignEmHeight));
    }
}
