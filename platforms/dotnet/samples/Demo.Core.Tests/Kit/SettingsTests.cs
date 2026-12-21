using Demo.Core.Design;
using Demo.Core.Kit;
using Demo.Core.L10n;
using Demo.Core.Tests.Support;
using Xunit;

namespace Demo.Core.Tests.Kit;

public class SettingsTests
{
    // describe: AppSettings (Swift ThemeMode in @AppStorage("themeMode"), Localizer.language in "appLanguage")
    [Fact(DisplayName = "starts on System for both when nothing is saved")]
    public async Task StartsOnSystemForBothWhenNothingIsSaved()
    {
        var settings = await AppSettings.Open(new MemoryStorage());
        Assert.Equal(ThemeChoice.System, settings.Theme);
        Assert.Equal(LanguageChoice.System, settings.Language);
    }

    [Fact(DisplayName = "keeps the theme and the language across a reopen of the same storage")]
    public async Task KeepsTheThemeAndTheLanguageAcrossAReopenOfTheSameStorage()
    {
        var storage = new MemoryStorage();
        var first = await AppSettings.Open(storage);
        await first.SetTheme(ThemeChoice.Light);
        await first.SetLanguage(LanguageChoice.Uk);
        var again = await AppSettings.Open(storage);
        Assert.Equal(ThemeChoice.Light, again.Theme);
        Assert.Equal(LanguageChoice.Uk, again.Language);
    }

    [Fact(DisplayName = "writes the two Swift keys with their raw values and nothing else")]
    public async Task WritesTheTwoSwiftKeysWithTheirRawValuesAndNothingElse()
    {
        var storage = new MemoryStorage();
        var settings = await AppSettings.Open(storage);
        await settings.SetTheme(ThemeChoice.Dark);
        await settings.SetLanguage(LanguageChoice.Pl);
        var entries = storage.Entries().OrderBy(e => e.Key, StringComparer.Ordinal).ToList();
        Assert.Equal(new[] { ("appLanguage", "pl"), ("themeMode", "dark") }, entries);
    }

    [Fact(DisplayName = "takes a saved value it does not know for System")]
    public async Task TakesASavedValueItDoesNotKnowForSystem()
    {
        var storage = new MemoryStorage();
        await storage.SetItem("themeMode", "sepia");
        await storage.SetItem("appLanguage", "de");
        var settings = await AppSettings.Open(storage);
        Assert.Equal((ThemeChoice.System, LanguageChoice.System), (settings.Theme, settings.Language));
    }

    [Fact(DisplayName = "tells its listeners when a choice changes, and not when it is chosen again")]
    public async Task TellsItsListenersWhenAChoiceChangesAndNotWhenItIsChosenAgain()
    {
        var settings = await AppSettings.Open(new MemoryStorage());
        var seen = new List<string>();
        var stop = settings.Subscribe(() => seen.Add(settings.Theme.ToString().ToLowerInvariant() + "/" + settings.Language.ToString().ToLowerInvariant()));
        await settings.SetTheme(ThemeChoice.Light);
        await settings.SetTheme(ThemeChoice.Light);
        await settings.SetLanguage(LanguageChoice.Pl);
        stop();
        await settings.SetTheme(ThemeChoice.Dark);
        Assert.Equal(new[] { "light/system", "light/pl" }, seen);
    }

    [Fact(DisplayName = "lists the choices as Swift does: System, Light, Dark and System, English, Українська, Polski")]
    public void ListsTheChoicesAsSwiftDoes()
    {
        Assert.Equal(new[] { ThemeChoice.System, ThemeChoice.Light, ThemeChoice.Dark }, Settings.ThemeModes);
        Assert.Equal(
            Dump.Of(new List<AppLanguage>
            {
                new(LanguageChoice.System, null),
                new(LanguageChoice.En, "English"),
                new(LanguageChoice.Uk, "Українська"),
                new(LanguageChoice.Pl, "Polski"),
            }),
            Dump.Of(Settings.AppLanguages));
    }

    // describe: what System means
    [Fact(DisplayName = "follows the operating system scheme for the theme, and dark when it does not say")]
    public void FollowsTheOperatingSystemSchemeForTheThemeAndDarkWhenItDoesNotSay()
    {
        Assert.Equal(ThemeMode.Light, Settings.ResolveTheme(ThemeChoice.System, ThemeMode.Light));
        Assert.Equal(ThemeMode.Dark, Settings.ResolveTheme(ThemeChoice.System, ThemeMode.Dark));
        Assert.Equal(ThemeMode.Dark, Settings.ResolveTheme(ThemeChoice.System, null));
        Assert.Equal(ThemeMode.Light, Settings.ResolveTheme(ThemeChoice.Light, ThemeMode.Dark));
    }

    [Fact(DisplayName = "picks the first preferred language the app has, else English")]
    public void PicksTheFirstPreferredLanguageTheAppHasElseEnglish()
    {
        Assert.Equal(Language.Uk, Settings.ResolveLanguage(LanguageChoice.System, ["de-DE", "uk-UA", "pl"]));
        Assert.Equal(Language.Pl, Settings.ResolveLanguage(LanguageChoice.System, ["PL_pl"]));
        Assert.Equal(Language.En, Settings.ResolveLanguage(LanguageChoice.System, ["fr"]));
        Assert.Equal(Language.En, Settings.ResolveLanguage(LanguageChoice.System, []));
        Assert.Equal(Language.Pl, Settings.ResolveLanguage(LanguageChoice.Pl, ["uk"]));
    }

    // Not ported (expo only): describe "where the choices are kept" (3 tests): createSettingsStorage, localStorage and
    // AsyncStorage are React Native / browser only.
}
