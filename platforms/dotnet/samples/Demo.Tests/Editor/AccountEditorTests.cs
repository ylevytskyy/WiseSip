using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.VisualTree;
using Demo.Core.L10n;
using Demo.Tests.Look;
using Demo.Tests.Sidebar;
using Xunit;

namespace Demo.Tests.Editor;

/// <summary>platforms/expo/verify/e2e/editor.spec.ts, "account editor behaviour", on the real sheet.</summary>
public class AccountEditorTests
{
    private static LookWindow Open(bool editor) =>
        // Like the Expo spec (?profiles=...&editor=1): the real clock and no script, so a registration can finish.
        LookHarness.OpenArgs(editor
            ? ["profiles=" + LookStates.EditorProfiles, "editor=1", "theme=dark", "lang=en", "capture=flat"]
            : ["profiles=" + LookStates.EditorProfiles, "theme=dark", "lang=en", "capture=flat"]);

    private static string T(string key) => Strings.T(key);

    internal static IEnumerable<Control> Controls(Control root) => root.GetVisualDescendants().OfType<Control>();

    internal static Control Named(Control root, string name) =>
        Controls(root).FirstOrDefault(c => AutomationProperties.GetName(c) == name && c.IsEffectivelyVisible)
        ?? throw new InvalidOperationException("no control named " + name + " in " + AutomationProperties.GetAutomationId(root));

    internal static Control Sheet(LookWindow w) => w.Find("account-editor-sheet") ?? throw new InvalidOperationException("the sheet is not open");

    internal static Control Row(LookWindow w, string user) => w.Find("editor-row-" + user) ?? throw new InvalidOperationException("no row " + user);

    internal static IReadOnlyList<string> Texts(Control root) => SidebarTests.TextsOf(root);

    internal static void Type(LookWindow w, Control sheet, string label, string text)
    {
        var box = Assert.IsType<TextBox>(Named(sheet, label));
        box.Focus();
        box.SelectAll();
        w.Window.KeyTextInput(text);
        w.Pump();
    }

    private static void Until(Func<bool> condition, string what) => LookHarness.PumpUntil(() => { Dispatcher_RunJobs(); return condition(); }, what);

    private static void Dispatcher_RunJobs() => Avalonia.Threading.Dispatcher.UIThread.RunJobs();

    // describe: account editor behaviour
    [AvaloniaFact(DisplayName = "the \"...\" button of the account card opens the sheet on the first profile, and Done closes it")]
    public void TheSheetOpensOnTheFirstProfileAndDoneClosesIt()
    {
        using var w = Open(editor: false);
        Assert.Null(w.Find("account-editor"));
        Until(() => Texts(w.Find("sidebar")!).Contains("Alice (1171)"), "Alice in the account card");
        // NOT-1:1: the "..." menu and its Manage Accounts item belong to the menu slice; the same action opens the sheet here.
        w.Launch.Observer.Actions.OpenAccountEditor();
        w.Pump();
        var sheet = Sheet(w);
        Assert.Contains(T("accountEditorTitle"), Texts(sheet));
        Assert.Contains(T("accountEditorEditAccountTitle"), Texts(sheet));
        Assert.Equal("1171", Assert.IsType<TextBox>(Named(sheet, T("accountEditorFieldUser"))).Text);
        var password = Assert.IsType<TextBox>(Named(sheet, T("accountEditorFieldPassword")));
        Until(() => password.Text == "test1171", "the saved password");
        Assert.NotEqual('\0', password.PasswordChar);
        var done = Controls(sheet).Where(c => AutomationProperties.GetName(c) == T("accountEditorDone")).Last();
        SidebarTests.Click(w, done);
        Assert.Null(w.Find("account-editor"));
    }

    [AvaloniaFact(DisplayName = "the register switch of Spare registers it, and switching it off unregisters it")]
    public void TheSwitchOfSpareRegistersAndUnregisters()
    {
        using var w = Open(editor: true);
        var spare = Row(w, "1173");
        Assert.DoesNotContain(T("registrationOnline"), Texts(spare));
        SidebarTests.Click(w, Named(spare, T("accountEditorRegisterSwitch")));
        Until(() => Texts(Row(w, "1173")).Contains(T("registrationOnline")), "Spare to be online");
        SidebarTests.Click(w, Named(Row(w, "1173"), T("accountEditorRegisterSwitch")));
        Until(() => !Texts(Row(w, "1173")).Contains(T("registrationOnline")), "Spare to go offline");
        Assert.Contains(T("registrationOnline"), Texts(Row(w, "1171")));
    }

    [AvaloniaFact(DisplayName = "a new account with nothing filled in shows the three error texts")]
    public void ANewAccountShowsTheThreeErrors()
    {
        using var w = Open(editor: true);
        var sheet = Sheet(w);
        SidebarTests.Click(w, Named(sheet, T("accountEditorAddButton")));
        Assert.Contains(T("accountEditorNewAccountTitle"), Texts(sheet));
        Type(w, sheet, T("accountEditorFieldPort"), "70000");
        SidebarTests.Click(w, Named(sheet, T("accountEditorSave")));
        Until(() => Texts(sheet).Contains(T("accountEditorErrorEmptyUser")), "the errors");
        Assert.Contains(T("accountEditorErrorEmptyDomain"), Texts(sheet));
        Assert.Contains(T("accountEditorErrorInvalidPort"), Texts(sheet));
    }

    [AvaloniaFact(DisplayName = "a new account is saved into the list, and deleted after the confirmation")]
    public void ANewAccountIsSavedAndDeleted()
    {
        using var w = Open(editor: true);
        var sheet = Sheet(w);
        SidebarTests.Click(w, Named(sheet, T("accountEditorAddButton")));
        Type(w, sheet, T("accountEditorFieldLabel"), "Desk");
        Type(w, sheet, T("accountEditorFieldUser"), "1180");
        Type(w, sheet, T("accountEditorFieldDomain"), "127.0.0.1");
        SidebarTests.Click(w, Named(sheet, "TCP"));
        SidebarTests.Click(w, Named(sheet, T("accountEditorSave")));
        Until(() => w.Find("editor-row-1180") is not null, "the new row");
        Assert.Contains("Desk", Texts(Row(w, "1180")));
        Assert.Contains("1180@127.0.0.1:5060 · TCP", Texts(Row(w, "1180")));
        Assert.Contains(T("accountEditorEditAccountTitle"), Texts(sheet));

        SidebarTests.Click(w, Named(sheet, T("accountEditorDeleteButton")));
        var confirm = w.Find("delete-confirm") ?? throw new InvalidOperationException("no confirmation");
        Assert.Contains(Strings.T("accountEditorDeleteConfirmMessage", "Desk"), Texts(confirm));
        SidebarTests.Click(w, Named(confirm, T("accountEditorCancel")));
        Assert.Null(w.Find("delete-confirm"));
        Assert.NotNull(w.Find("editor-row-1180"));
        SidebarTests.Click(w, Named(sheet, T("accountEditorDeleteButton")));
        SidebarTests.Click(w, Named(w.Find("delete-confirm")!, T("accountEditorDeleteConfirmAction")));
        Until(() => w.Find("editor-row-1180") is null, "the row to go");
    }

    [AvaloniaFact(DisplayName = "the delete confirmation card has the 1 px hairline border of the TS card")]
    public void TheDeleteConfirmationCardHasAHairlineBorder()
    {
        using var w = Open(editor: true);
        var sheet = Sheet(w);
        SidebarTests.Click(w, Named(sheet, T("accountEditorDeleteButton")));
        var confirm = w.Find("delete-confirm") ?? throw new InvalidOperationException("no confirmation");
        var card = Controls(confirm).OfType<Border>().First(b => b.Width == 300);
        Assert.Equal(new Avalonia.Thickness(1), card.BorderThickness);
        Assert.NotNull(card.BorderBrush);
    }

    [AvaloniaFact(DisplayName = "saving a switched-on profile reads Save & Register and registers it again")]
    public void SavingASwitchedOnProfileReadsSaveAndRegister()
    {
        using var w = Open(editor: true);
        var sheet = Sheet(w);
        SidebarTests.Click(w, Named(sheet, T("accountEditorSaveAndRegister")));
        Until(() => w.Find("editor-row-1171") is not null, "the row");
        Type(w, sheet, T("accountEditorFieldLabel"), "Alice renamed");
        SidebarTests.Click(w, Named(sheet, T("accountEditorSaveAndRegister")));
        Until(() => Texts(Row(w, "1171")).Contains("Alice renamed"), "the renamed row");
        Until(() => Texts(Row(w, "1171")).Contains(T("registrationOnline")), "Alice to be online");
        SidebarTests.Click(w, Named(Row(w, "1173"), "Spare (1173)"));
        Assert.NotNull(Named(sheet, T("accountEditorSave")));
    }
}
