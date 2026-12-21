using Demo.Core.Design;
using Demo.Core.L10n;

namespace Demo.Core.View;

public sealed record Query(ThemeMode? Theme, Language? Lang, bool Flat)
{
    /// <summary>Reads ?theme=dark|light&lang=en|uk|pl&capture=flat; an absent or unknown key is left open.</summary>
    public static Query ParseQuery(string search)
    {
        var p = new UrlSearchParams(search);
        var theme = p.Get("theme");
        var lang = p.Get("lang");
        return new Query(
            theme switch { "light" => ThemeMode.Light, "dark" => ThemeMode.Dark, _ => null },
            lang switch { "en" => Language.En, "uk" => Language.Uk, "pl" => Language.Pl, _ => null },
            p.Get("capture") == "flat");
    }
}
