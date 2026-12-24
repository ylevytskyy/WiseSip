using System.Text.Json;
using System.Text.RegularExpressions;
using Demo.Core.Design;
using Xunit;

namespace Demo.Core.Tests.Design;

// Ports platforms/expo/wise_sip_demo/src/design/__tests__/icons.test.ts. The SF Symbol -> glyph name pairs are read from icons.tsx
// (the TS source of truth), the codepoints from the MaterialCommunityIcons glyph map, never from IconTable itself.
public class IconTableTests
{
    private static string RepoRoot()
    {
        for (var dir = new DirectoryInfo(AppContext.BaseDirectory); dir != null; dir = dir.Parent)
            if (Directory.Exists(Path.Combine(dir.FullName, "specs")) && Directory.Exists(Path.Combine(dir.FullName, "platforms")))
                return dir.FullName;
        throw new DirectoryNotFoundException("repository root (a folder with specs/ and platforms/) not found above " + AppContext.BaseDirectory);
    }

    private static string ExpoSample() => Path.Combine(RepoRoot(), "platforms", "expo", "wise_sip_demo");

    /// <summary>The iconTable entries of icons.tsx, in file order.</summary>
    private static List<(string Symbol, string Glyph)> TsTable()
    {
        var text = File.ReadAllText(Path.Combine(ExpoSample(), "src", "design", "icons.tsx"));
        var start = text.IndexOf("export const iconTable = {", StringComparison.Ordinal);
        var end = text.IndexOf("} as const;", start, StringComparison.Ordinal);
        Assert.True(start >= 0 && end > start, "icons.tsx: the iconTable block was not found");
        return Regex.Matches(text[start..end], @"'([^']+)':\s*'([^']+)'").Select(m => (m.Groups[1].Value, m.Groups[2].Value)).ToList();
    }

    // describe: icon table
    [Fact(DisplayName = "maps every SF Symbol to a MaterialCommunityIcons glyph that exists")]
    public void MapsEverySfSymbolToAGlyphThatExists()
    {
        var table = TsTable();
        Assert.True(table.Count > 30);
        Assert.Equal(table.Select(t => t.Symbol), IconTable.Names);

        var glyphMapPath = Path.Combine(ExpoSample(), "node_modules", "@expo", "vector-icons", "build", "vendor",
            "react-native-vector-icons", "glyphmaps", "MaterialCommunityIcons.json");
        Assert.SkipUnless(File.Exists(glyphMapPath),
            $"the glyph map is not installed ({glyphMapPath}); run npm install in platforms/expo/wise_sip_demo to check the codepoints");

        var glyphs = JsonSerializer.Deserialize<Dictionary<string, int>>(File.ReadAllText(glyphMapPath))!;
        foreach (var (symbol, glyph) in table)
        {
            Assert.True(glyphs.ContainsKey(glyph), $"{symbol} -> {glyph}: not in the glyph map");
            Assert.Equal(glyphs[glyph], IconTable.CodePoint(symbol));
        }
    }

    [Fact(DisplayName = "covers the symbols the Swift views use")]
    public void CoversTheSymbolsTheSwiftViewsUse()
    {
        foreach (var name in new[] { "phone.fill", "video.fill", "phone.down.fill", "sidebar.left", "sidebar.right", "arrow.triangle.merge" })
            Assert.Contains(name, IconTable.Names);
    }

    // describe: icon table (C# surface)
    [Fact(DisplayName = "phone.fill is the MaterialCommunityIcons phone glyph, one supplementary-plane character")]
    public void PhoneFillIsOneSupplementaryPlaneCharacter()
    {
        // 0xF03F2 is "phone" in MaterialCommunityIcons.json (read from the glyph map by hand).
        Assert.Equal(0xF03F2, IconTable.CodePoint("phone.fill"));
        Assert.Equal("\U000F03F2", IconTable.Glyph("phone.fill"));
        Assert.Equal(2, IconTable.Glyph("phone.fill").Length);
    }

    [Fact(DisplayName = "an unknown SF Symbol throws ArgumentException naming it")]
    public void UnknownSymbolThrows()
    {
        var e = Assert.Throws<ArgumentException>(() => IconTable.CodePoint("no.such.symbol"));
        Assert.Contains("no.such.symbol", e.Message);
        Assert.Throws<ArgumentException>(() => IconTable.Glyph("no.such.symbol"));
    }

    [Fact(DisplayName = "the font family and its resource folder are the ones the Demo embeds")]
    public void FontNames()
    {
        Assert.Equal("Material Design Icons", IconTable.FontFamilyName);
        Assert.Equal("avares://Demo/Assets/Fonts#Material Design Icons", IconTable.FontUri);
    }
}
