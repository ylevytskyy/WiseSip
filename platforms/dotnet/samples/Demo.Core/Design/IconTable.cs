namespace Demo.Core.Design;

/// <summary>
/// The SF Symbol names of the Expo sample (design/icons.tsx) and their MaterialCommunityIcons codepoints. The web build
/// draws that font, so the .NET demo embeds it (Demo/Assets/Fonts) and draws each icon as one glyph character.
/// The entries are generated (IconTable.g.cs, tools/gen-icons.mjs).
/// </summary>
public static partial class IconTable
{
    public const string FontFamilyName = "Material Design Icons";
    public const string FontUri = "avares://Demo/Assets/Fonts#Material Design Icons";

    // A static constructor runs after every field initializer of both files, so the order of the partial parts cannot matter.
    private static readonly Dictionary<string, int> Lookup;

    static IconTable()
    {
        Lookup = Entries.ToDictionary(e => e.Symbol, e => e.CodePoint);
        Names = Entries.Select(e => e.Symbol).ToArray();
    }

    /// <summary>Every SF Symbol name, in the order of icons.tsx.</summary>
    public static IReadOnlyList<string> Names { get; }

    public static int CodePoint(string sfSymbol) =>
        Lookup.TryGetValue(sfSymbol, out var codePoint)
            ? codePoint
            : throw new ArgumentException($"unknown SF Symbol '{sfSymbol}'", nameof(sfSymbol));

    /// <summary>The glyph as a string: one character of the supplementary private-use plane (a surrogate pair).</summary>
    public static string Glyph(string sfSymbol) => char.ConvertFromUtf32(CodePoint(sfSymbol));
}
