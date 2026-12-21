using Demo.Core.L10n;
using Xunit;

namespace Demo.Core.Tests.L10n;

// Port of platforms/expo/wise_sip_demo/src/l10n/__tests__/strings.test.ts (slice Strings).
public class StringsTests
{
    // describe: localization tables
    [Fact(DisplayName = "en holds the full localization set")]
    public void EnHoldsFullSet()
    {
        Assert.True(Strings.Keys(Language.En).Count > 200);
        Assert.Equal("Online", Strings.T("registrationOnline"));
        Assert.Equal("Remove \"%@\" and its saved password from Keychain?", Strings.T("accountEditorDeleteConfirmMessage"));
    }

    [Theory(DisplayName = "has exact key parity with en")]
    [InlineData(Language.En)]
    [InlineData(Language.Uk)]
    [InlineData(Language.Pl)]
    public void KeyParity(Language language)
    {
        var enKeys = Strings.Keys(Language.En).Order(StringComparer.Ordinal).ToArray();
        Assert.Equal(enKeys, Strings.Keys(language).Order(StringComparer.Ordinal).ToArray());
        Strings.SetLanguage(language);
        try
        {
            foreach (var key in enKeys) Assert.NotEmpty(Strings.T(key));
        }
        finally { Strings.SetLanguage(Language.En); }
    }
}
