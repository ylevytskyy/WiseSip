using System.Globalization;
using Demo.Core.Design;
using Demo.Core.L10n;

namespace Demo.Core.Kit;

/// <summary>Swift ThemeMode: System follows the operating system.</summary>
public enum ThemeChoice { System, Light, Dark }

/// <summary>Swift AppLanguage: System picks the first preferred language the app has.</summary>
public enum LanguageChoice { System, En, Uk, Pl }

/// <summary>An entry of the language list; System has no endonym (Title null).</summary>
public sealed record AppLanguage(LanguageChoice Id, string? Title);

public static class Settings
{
    /// <summary>The keys Swift writes to UserDefaults. Appearance and language only: no secret is ever kept here.</summary>
    internal const string ThemeKey = "themeMode";

    internal const string LanguageKey = "appLanguage";

    public static IReadOnlyList<ThemeChoice> ThemeModes { get; } = [ThemeChoice.System, ThemeChoice.Light, ThemeChoice.Dark];

    /// <summary>Swift AppLanguage.allCases with its endonyms; System has none (its title is the localised "System").</summary>
    public static IReadOnlyList<AppLanguage> AppLanguages { get; } =
    [
        new(LanguageChoice.System, null),
        new(LanguageChoice.En, "English"),
        new(LanguageChoice.Uk, "Українська"),
        new(LanguageChoice.Pl, "Polski"),
    ];

    internal static string ThemeRaw(ThemeChoice c) => c switch
    {
        ThemeChoice.Light => "light",
        ThemeChoice.Dark => "dark",
        _ => "system",
    };

    internal static ThemeChoice? ThemeFromRaw(string? raw) => raw switch
    {
        "system" => ThemeChoice.System,
        "light" => ThemeChoice.Light,
        "dark" => ThemeChoice.Dark,
        _ => null,
    };

    internal static string LanguageRaw(LanguageChoice c) => c switch
    {
        LanguageChoice.En => "en",
        LanguageChoice.Uk => "uk",
        LanguageChoice.Pl => "pl",
        _ => "system",
    };

    internal static LanguageChoice? LanguageFromRaw(string? raw) => raw switch
    {
        "system" => LanguageChoice.System,
        "en" => LanguageChoice.En,
        "uk" => LanguageChoice.Uk,
        "pl" => LanguageChoice.Pl,
        _ => null,
    };

    /// <summary>Swift ThemeEnvironmentView: an explicit mode wins, System takes the operating system's scheme (dark when it does not say).</summary>
    public static ThemeMode ResolveTheme(ThemeChoice choice, ThemeMode? system) => choice switch
    {
        ThemeChoice.System => system == ThemeMode.Light ? ThemeMode.Light : ThemeMode.Dark,
        ThemeChoice.Light => ThemeMode.Light,
        _ => ThemeMode.Dark,
    };

    /// <summary>Swift Localizer.resolvedCode: Bundle.preferredLocalizations over the supported codes, English when none matches.</summary>
    public static Language ResolveLanguage(LanguageChoice choice, IReadOnlyList<string> preferred)
    {
        switch (choice)
        {
            case LanguageChoice.En: return Language.En;
            case LanguageChoice.Uk: return Language.Uk;
            case LanguageChoice.Pl: return Language.Pl;
        }
        foreach (var tag in preferred)
        {
            var primary = tag.ToLowerInvariant().Split('-', '_')[0];
            if (primary == "en") return Language.En;
            if (primary == "uk") return Language.Uk;
            if (primary == "pl") return Language.Pl;
        }
        return Language.En;
    }

    /// <summary>The languages the system prefers, first the most wanted: the current UI culture (the TS reads navigator.languages).</summary>
    public static IReadOnlyList<string> SystemLanguages()
    {
        var name = CultureInfo.CurrentUICulture.Name;
        return name == "" ? [] : [name];
    }
}

/// <summary>The theme and the language the user chose in the "..." menu, kept in a storage (Swift @AppStorage and Localizer).</summary>
public sealed class AppSettings
{
    private readonly List<Action> _listeners = [];
    private readonly IKeyValueStorage _storage;

    private AppSettings(IKeyValueStorage storage, ThemeChoice theme, LanguageChoice language)
    {
        _storage = storage;
        Theme = theme;
        Language = language;
    }

    public ThemeChoice Theme { get; private set; }

    public LanguageChoice Language { get; private set; }

    public static async Task<AppSettings> Open(IKeyValueStorage storage)
    {
        var theme = await Read(storage, Settings.ThemeKey);
        var language = await Read(storage, Settings.LanguageKey);
        return new AppSettings(
            storage,
            Settings.ThemeFromRaw(theme) ?? ThemeChoice.System,
            Settings.LanguageFromRaw(language) ?? LanguageChoice.System);
    }

    // A storage that fails to read counts as empty (the TS catches to null).
    private static async Task<string?> Read(IKeyValueStorage storage, string key)
    {
        try
        {
            return await storage.GetItem(key);
        }
        catch
        {
            return null;
        }
    }

    private async Task Write(string key, string value)
    {
        try
        {
            await _storage.SetItem(key, value);
        }
        catch
        {
            // a failed write keeps the choice for this session only
        }
    }

    public async Task SetTheme(ThemeChoice theme)
    {
        if (theme == Theme) return;
        Theme = theme;
        Notify();
        await Write(Settings.ThemeKey, Settings.ThemeRaw(theme));
    }

    public async Task SetLanguage(LanguageChoice language)
    {
        if (language == Language) return;
        Language = language;
        Notify();
        await Write(Settings.LanguageKey, Settings.LanguageRaw(language));
    }

    public Action Subscribe(Action listener)
    {
        if (!_listeners.Contains(listener)) _listeners.Add(listener);
        return () => _listeners.Remove(listener);
    }

    private void Notify()
    {
        foreach (var l in _listeners.ToArray()) l();
    }
}
