using Demo.Core.L10n;
using Xunit;

namespace Demo.Core.Tests.L10n;

// Port of platforms/expo/wise_sip_demo/src/l10n/__tests__/translate.test.ts (slice Strings). Strings.Current is static: no parallel runs.
[Collection("Strings language")]
public class TranslateTests : IDisposable
{
    public void Dispose() => Strings.SetLanguage(Language.En);

    // describe: t
    [Fact(DisplayName = "fills %@ and %d from the arguments in order")]
    public void FillsInOrder() => Assert.Equal("Registered at 21:27 for 59 min", Strings.T("accountRegisteredStatus", "21:27", 59));

    [Fact(DisplayName = "fills %lld like %d")]
    public void FillsLld() => Assert.Equal("lost 7", Strings.T("inspectorCounterLost", 7));

    [Fact(DisplayName = "speaks the chosen language")]
    public void SpeaksLanguage()
    {
        Strings.SetLanguage(Language.Uk);
        Assert.Equal("У мережі", Strings.T("registrationOnline"));
        Assert.Equal("2 пропущених", Strings.T("recentsMissedCount", 2));
    }

    [Fact(DisplayName = "leaves a lone percent sign alone")]
    public void LonePercent() => Assert.Equal("%", Strings.T("inspectorUnitPercent"));

    // Not in the TS tests; t() semantics from strings.ts:20-24.
    [Fact(DisplayName = "leaves a placeholder with no argument left as written and prints numbers without trailing zeros")]
    public void ExtraPlaceholdersStay()
    {
        Assert.Equal("Registered at 21:27 for %d min", Strings.T("accountRegisteredStatus", "21:27"));
        Assert.Equal("2 missed", Strings.T("recentsMissedCount", 2.0));
    }

    [Fact(DisplayName = "throws for a key en does not have")]
    public void UnknownKeyThrows() => Assert.Throws<KeyNotFoundException>(() => Strings.T("noSuchKey"));
}
