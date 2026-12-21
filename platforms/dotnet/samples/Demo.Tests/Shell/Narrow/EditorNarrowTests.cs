using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Demo.Core.L10n;
using Demo.Tests.Editor;
using Demo.Tests.Look;
using Demo.Tests.Sidebar;
using Xunit;

namespace Demo.Tests.Shell.Narrow;

/// <summary>AccountEditor.tsx on a phone: one column, the list page with the form pushed on it, a back button.</summary>
public class EditorNarrowTests
{
    private const string Profiles = "profiles=" + LookStates.EditorProfiles;

    private static LookWindow Open(int width, int height, params string[] tokens) =>
        // The real clock and no script, like the wide editor tests, so that a registration can finish.
        LookHarness.OpenArgs([.. tokens, "theme=dark", "lang=en", "capture=flat"], width, height);

    private static string T(string key) => Strings.T(key);

    private static bool Shown(Control root, string name) =>
        AccountEditorTests.Controls(root).Any(c => AutomationProperties.GetName(c) == name && c.IsEffectivelyVisible);

    private static bool SaveShown(Control root) =>
        AccountEditorTests.Controls(root).Any(c => AutomationProperties.GetName(c)?.StartsWith(T("accountEditorSave"), StringComparison.Ordinal) == true && c.IsEffectivelyVisible);

    private static void Press(LookWindow w, string name) => SidebarTests.Click(w, AccountEditorTests.Named(AccountEditorTests.Sheet(w), name));

    // describe: the account editor on a phone
    [AvaloniaFact(DisplayName = "fills the window and opens on the list page when there are profiles")]
    public void OpensOnTheListPage()
    {
        using var w = Open(390, 844, Profiles, "editor=1");
        var sheet = AccountEditorTests.Sheet(w);
        var box = NarrowHost.Box(w, sheet);
        Assert.Equal([0, 0, 390, 844], [box.X, box.Y, box.Width, box.Height]);
        Assert.True(AccountEditorTests.Row(w, "1171").IsEffectivelyVisible);
        Assert.True(Shown(sheet, "Alice (1171)"));
        Assert.False(Shown(sheet, T("accountEditorFieldUser")));
        Assert.False(SaveShown(sheet), "the list page has Done only");
        Assert.True(Shown(sheet, T("accountEditorDone")));
    }

    [AvaloniaFact(DisplayName = "a tap on a row pushes the form page with a back button, and the back button returns to the list")]
    public void ARowPushesTheFormAndBackReturns()
    {
        using var w = Open(390, 844, Profiles, "editor=1");
        var sheet = AccountEditorTests.Sheet(w);
        Press(w, "Bob (1172)");
        Assert.Equal("1172", Assert.IsType<TextBox>(AccountEditorTests.Named(sheet, T("accountEditorFieldUser"))).Text);
        Assert.True(SaveShown(sheet));
        Assert.False(Shown(sheet, "Alice (1171)"), "the list page is covered by the form page");
        var back = AccountEditorTests.Named(sheet, T("accountEditorTitle"));
        Assert.True(NarrowHost.Box(w, back).Height >= 44, "the back button is a 44 pt target, not " + NarrowHost.Box(w, back) + " " + back.GetType().Name);
        SidebarTests.Click(w, back);
        Assert.True(Shown(sheet, "Alice (1171)"));
        Assert.False(Shown(sheet, T("accountEditorFieldUser")));
    }

    [AvaloniaFact(DisplayName = "the + button pushes a blank form page")]
    public void PlusPushesABlankForm()
    {
        using var w = Open(390, 844, Profiles, "editor=1");
        var sheet = AccountEditorTests.Sheet(w);
        var add = AccountEditorTests.Named(sheet, T("accountEditorAddButton"));
        var box = NarrowHost.Box(w, add);
        Assert.Equal([44, 44], [box.Width, box.Height]);
        SidebarTests.Click(w, add);
        Assert.Equal("", Assert.IsType<TextBox>(AccountEditorTests.Named(sheet, T("accountEditorFieldUser"))).Text);
        Assert.Contains(T("accountEditorNewAccountTitle"), SidebarTests.TextsOf(sheet));
    }

    [AvaloniaFact(DisplayName = "an empty list opens on the form page")]
    public void AnEmptyListOpensOnTheForm()
    {
        using var w = Open(390, 844, "editor=1");
        var sheet = AccountEditorTests.Sheet(w);
        Assert.Equal(390, NarrowHost.Box(w, sheet).Width);
        Assert.True(Shown(sheet, T("accountEditorFieldUser")));
        Assert.True(SaveShown(sheet));
    }

    [AvaloniaFact(DisplayName = "the transport segment stretches across the form and is 32 high")]
    public void TheSegmentStretches()
    {
        using var w = Open(390, 844, Profiles, "editor=1");
        Press(w, "Bob (1172)");
        var udp = AccountEditorTests.Named(AccountEditorTests.Sheet(w), "UDP");
        var segment = NarrowHost.Box(w, udp.Parent!.Parent!.Parent as Control ?? udp);
        Assert.InRange(segment.Width, 390 - 32 - 1, 390 - 32 + 1);
        Assert.Equal(32, NarrowHost.Box(w, udp).Height);
    }

    [AvaloniaFact(DisplayName = "the header and the footer keep clear of the status bar and the home indicator")]
    public void TheSheetKeepsClearOfTheSafeArea()
    {
        using var w = Open(390, 844, Profiles, "editor=1", "insets=47,0,34,0");
        var sheet = AccountEditorTests.Sheet(w);
        var title = AccountEditorTests.Controls(sheet).OfType<TextBlock>().First(t => t.Text == T("accountEditorTitle"));
        Assert.True(NarrowHost.Box(w, title).Y >= 47 + 12 - 0.5, "the title starts under the status bar");
        var done = AccountEditorTests.Named(sheet, T("accountEditorDone"));
        Assert.True(NarrowHost.Box(w, AccountEditorTests.Controls(sheet).OfType<Button>().Last(b => AutomationProperties.GetName(b) == T("accountEditorDone"))).Bottom <= 844 - 34 + 0.5, "Done ends above the home indicator");
        Assert.NotNull(done);
        Press(w, "Bob (1172)");
        var back = AccountEditorTests.Named(sheet, T("accountEditorTitle"));
        Assert.True(NarrowHost.Box(w, back).Y >= 47 - 0.5, "the back button starts under the status bar");
    }
}
