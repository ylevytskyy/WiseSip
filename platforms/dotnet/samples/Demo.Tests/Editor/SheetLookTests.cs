using Avalonia.Headless.XUnit;
using Avalonia.Media.Imaging;
using Demo.Tests.Look;
using Xunit;

namespace Demo.Tests.Editor;

/// <summary>The sheet of the account editor (editor.spec.ts "the sheet of &lt;name&gt; is within 2% of the picture"): region 260,113,660x534 of the launched state.</summary>
public class SheetLookTests
{
    public static readonly Region Sheet = new(260, 113, 660, 534);

    private static string RepoRoot()
    {
        for (var dir = new DirectoryInfo(AppContext.BaseDirectory); dir != null; dir = dir.Parent)
            if (Directory.Exists(Path.Combine(dir.FullName, "specs")) && Directory.Exists(Path.Combine(dir.FullName, "platforms")))
                return dir.FullName;
        throw new DirectoryNotFoundException("repository root not found above " + AppContext.BaseDirectory);
    }

    [Trait("Category", "Look")]
    [AvaloniaTheory(DisplayName = "the sheet of the editor picture is within 2% of the picture")]
    [InlineData("accounts-editor-en")]
    [InlineData("accounts-editor-uk")]
    public void SheetIsWithinTheGates(string state)
    {
        var root = RepoRoot();
        using var window = LookHarness.Open(state);
        using var actual = window.Capture();
        using var reference = new Bitmap(Path.Combine(root, "specs", "dotnet-demo", "reference", state + ".png"));
        var (share, mean, diff) = LookCompare.Measure(actual, reference, Sheet, []);
        var logs = Path.Combine(root, ".logs", "dotnet-demo");
        Directory.CreateDirectory(logs);
        diff.Save(Path.Combine(logs, state + ".sheet.diff.png"), PngBitmapEncoderOptions.Default);
        SaveCrop(actual, Path.Combine(logs, state + ".sheet.actual.png"));
        File.AppendAllText(Path.Combine(logs, "m3ed-sheet.log"), $"sheet of {state}: share {share:0.0000} mean {mean:0.00}\n");
        Assert.True(LookCompare.WithinLimits(share, mean), $"{state} sheet: share {share:0.0000} (limit {LookCompare.Limit}), mean {mean:0.00} (limit {LookCompare.MeanLimit})");
    }

    private static void SaveCrop(Bitmap source, string path)
    {
        var pixels = LookCompare.ToRgba(source, out var width, out _);
        var data = new byte[Sheet.Width * Sheet.Height * 4];
        for (var y = 0; y < Sheet.Height; y++)
            Buffer.BlockCopy(pixels, ((Sheet.Y + y) * width + Sheet.X) * 4, data, y * Sheet.Width * 4, Sheet.Width * 4);
        LookCompare.FromRgba(Sheet.Width, Sheet.Height, data).Save(path, PngBitmapEncoderOptions.Default);
    }
}
