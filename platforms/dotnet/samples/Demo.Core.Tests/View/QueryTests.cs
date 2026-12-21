using Demo.Core.Design;
using Demo.Core.L10n;
using Demo.Core.View;
using Xunit;

namespace Demo.Core.Tests.View;

public class QueryTests
{
    // describe: parseQuery
    [Fact(DisplayName = "reads theme and language from the address")]
    public void ReadsThemeAndLanguage()
    {
        Assert.Equal(new Query(ThemeMode.Light, Language.Pl, false), Query.ParseQuery("?theme=light&lang=pl"));
    }

    [Fact(DisplayName = "leaves theme and language open when the address does not give a known one, so the saved choice decides")]
    public void LeavesOpen()
    {
        var open = new Query(null, null, false);
        Assert.Equal(open, Query.ParseQuery(""));
        Assert.Equal(open, Query.ParseQuery("?theme=x&lang=de"));
        Assert.Null(Query.ParseQuery("?theme=dark").Lang);
    }

    [Fact(DisplayName = "draws flat, as the in-app capture does, only for capture=flat")]
    public void FlatOnlyForCaptureFlat()
    {
        Assert.True(Query.ParseQuery("?capture=flat").Flat);
        Assert.False(Query.ParseQuery("?capture=glass").Flat);
        Assert.False(Query.ParseQuery("?accounts=1001").Flat);
    }

    [Fact(DisplayName = "ignores the keys of the launch (accounts, script, clock, preview, incoming)")]
    public void IgnoresLaunchKeys()
    {
        Assert.Equal(new Query(null, null, false),
            Query.ParseQuery("?accounts=1001:x&script=wait=3&clock=2026-01-01T07:05:13&preview=2&incoming=1003:6"));
    }
}
