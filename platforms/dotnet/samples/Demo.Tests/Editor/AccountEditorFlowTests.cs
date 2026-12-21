using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Avalonia.VisualTree;
using Demo.Core.L10n;
using Demo.Menu;
using Demo.Tests.Look;
using Demo.Tests.Sidebar;
using Xunit;

namespace Demo.Tests.Editor;

/// <summary>The account editor reached the way a person reaches it, with real clicks from the account card to the saved account.</summary>
public class AccountEditorFlowTests
{
    private static string T(string key) => Strings.T(key);

    // describe: account editor behaviour (end to end)
    [AvaloniaFact(DisplayName = "the \"...\" button, Manage Accounts..., an edit and Save & Register save and register the account")]
    public void TheMenuOpensTheEditorAndSaveAndRegisterSavesTheEdit()
    {
        using var w = LookHarness.OpenArgs(["profiles=" + LookStates.EditorProfiles, "theme=dark", "lang=en", "capture=flat"]);
        LookHarness.PumpUntil(() => AccountEditorTests.Texts(w.Find("sidebar")!).Contains("Alice (1171)"), "Alice in the account card");
        Assert.Null(w.Find("account-editor-sheet"));

        var sidebar = w.Find("sidebar") ?? throw new InvalidOperationException("no sidebar");
        Button? Find() => sidebar.GetVisualDescendants().OfType<Button>().FirstOrDefault(b => AutomationProperties.GetName(b) == T("accountMenuLabel"));
        LookHarness.PumpUntil(() => Find() is not null, "the \"...\" button of the account card");
        var button = Find()!;
        SidebarTests.Click(w, button);
        var manage = w.Window.GetVisualDescendants().OfType<MenuRow>().First(r => r.Title == T("menuManageAccounts"));
        SidebarTests.Click(w, manage);

        var sheet = AccountEditorTests.Sheet(w);
        Assert.Equal("1171", Assert.IsType<TextBox>(AccountEditorTests.Named(sheet, T("accountEditorFieldUser"))).Text);
        AccountEditorTests.Type(w, sheet, T("accountEditorFieldLabel"), "Alice renamed");
        SidebarTests.Click(w, AccountEditorTests.Named(sheet, T("accountEditorSaveAndRegister")));

        LookHarness.PumpUntil(() => AccountEditorTests.Texts(AccountEditorTests.Row(w, "1171")).Contains("Alice renamed"), "the renamed row");
        LookHarness.PumpUntil(() => AccountEditorTests.Texts(AccountEditorTests.Row(w, "1171")).Contains(T("registrationOnline")), "Alice to be online");
        SidebarTests.Click(w, sheet.GetVisualDescendants().OfType<Control>().Last(c => AutomationProperties.GetName(c) == T("accountEditorDone")));
        Assert.Null(w.Find("account-editor-sheet"));
        Assert.Contains(w.Launch.Observer.State.SignIn.Profiles, p => p.Label.Contains("Alice renamed", StringComparison.Ordinal));
    }
}
