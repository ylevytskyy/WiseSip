using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Demo.Tests.Look;
using Demo.Tests.Sidebar;
using Xunit;

namespace Demo.Tests.Shell.Narrow;

public class SafeAreaTests
{
    private const string Call = "accounts=1001:test1001";
    private const string Script = "script=wait=3,call=1003,wait-calls=1,wait=4";

    private static Thickness MarginOf(LookWindow window, string id) => window.Find(id)!.Margin;

    // describe: the stage inside the safe areas
    [AvaloniaFact(DisplayName = "keeps the top buttons and the control bar clear of the status bar and the home indicator")]
    public void KeepsTheTopButtonsAndTheControlBarClear()
    {
        // Wide window: the stage lays out as the TS safeArea test does, in a stage of its own (not narrow).
        using var window = NarrowHost.Open(1180, 760, Call, Script, "insets=47,3,34,5");
        Assert.Equal(new Thickness(14 + 5, 14 + 47, 14 + 3, 14 + 34), MarginOf(window, "stage-controls"));
    }

    [AvaloniaFact(DisplayName = "keeps the call list below the top buttons and the status bar")]
    public void KeepsTheCallListBelowTheTopButtons()
    {
        using var window = NarrowHost.Open(1180, 760, Call, Script, "insets=47,0,34,0");
        Assert.Equal(14 + 52 + 47, MarginOf(window, "stage-calls").Top);
    }

    [AvaloniaFact(DisplayName = "is unchanged with no insets (the web and the macOS-like window)")]
    public void IsUnchangedWithNoInsets()
    {
        using var window = NarrowHost.Open(1180, 760, Call, Script);
        Assert.Equal(new Thickness(14), MarginOf(window, "stage-controls"));
        Assert.Equal(new Thickness(14, 66, 14, 14), MarginOf(window, "stage-calls"));
    }

    [AvaloniaFact(DisplayName = "an insets token that is not four numbers leaves the window as it was")]
    public void ABadInsetsTokenIsIgnored()
    {
        using var window = NarrowHost.Open(1180, 760, Call, Script, "insets=47,0,34");
        Assert.Equal(new Thickness(14), MarginOf(window, "stage-controls"));
    }

    // describe: the sign-in button under the empty idle hero (idleSignIn.test.tsx)
    [AvaloniaFact(DisplayName = "shows on the narrow layout, where the stage hands it the sidebar toggle")]
    public void SignInShowsOnTheNarrowLayout()
    {
        using var window = NarrowHost.Open(390, 844, "script=wait=3");
        var button = Variants.Get(window, "Sign in");
        SidebarTests.Click(window, button);
        Assert.NotNull(window.Find("sidebar"));
        Assert.NotNull(window.Find("panel-sidebar"));
    }

    [AvaloniaFact(DisplayName = "is absent without the handler (the wide layout never passes one)")]
    public void SignInIsAbsentOnTheWideLayout()
    {
        using var window = NarrowHost.Open(1180, 760, "script=wait=3");
        Assert.Null(Variants.Find(window, "Sign in"));
    }
}
