using Avalonia;
using Avalonia.Automation;
using Avalonia.Automation.Peers;
using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Avalonia.VisualTree;
using Demo.Core.Design;
using Demo.Core.L10n;
using Demo.Menu;
using Demo.Tests.Look;
using Demo.Tests.Sidebar;
using Xunit;

namespace Demo.Tests.Shell.Narrow;

/// <summary>The "..." menu reached the way a phone reaches it: through the sidebar panel and the account card's own button.</summary>
public class MenuNarrowTests
{
    private static void OpenMenuFromThePanel(LookWindow window)
    {
        NarrowHost.Press(window, "Dialer");
        var sidebar = window.Find("sidebar") ?? throw new InvalidOperationException("no sidebar");
        var button = sidebar.GetVisualDescendants().OfType<Button>().First(b => AutomationProperties.GetName(b) == Strings.T("accountMenuLabel"));
        SidebarTests.Click(window, button);
    }

    private static MenuRow Row(LookWindow window, string title) =>
        window.Window.GetVisualDescendants().OfType<MenuRow>().First(r => r.Title == title);

    // describe: the account menu on a phone (accountMenu.test.tsx, narrow)
    [AvaloniaFact(DisplayName = "the account button of the sidebar panel opens the menu inside the window")]
    public void TheButtonOpensTheMenuInsideTheWindow()
    {
        using var window = NarrowHost.Open(390, 844, "accounts=1001:test1001,1002:test1002", "script=wait=3");
        OpenMenuFromThePanel(window);
        var menu = NarrowHost.Box(window, window.Find("account-menu") ?? throw new InvalidOperationException("the menu did not open"));
        Assert.True(menu.X >= 8 - 0.5 && menu.Right <= 390 - 8 + 0.5, $"menu {menu} inside the window with 8 to spare");
    }

    [AvaloniaFact(DisplayName = "a picker replaces the rows in the same panel under a back row instead of flying out")]
    public void APickerReplacesTheRowsUnderABackRow()
    {
        using var window = NarrowHost.Open(390, 844, "accounts=1001:test1001,1002:test1002", "script=wait=3");
        OpenMenuFromThePanel(window);
        SidebarTests.Click(window, Row(window, "Appearance"));
        Assert.Null(window.Find("account-submenu"));
        var panel = window.Find("account-menu")!;
        var rows = panel.GetVisualDescendants().OfType<MenuRow>().ToList();
        Assert.Equal(["Appearance", "System", "Light", "Dark"], rows.Select(r => r.Title));
        Assert.Equal(AutomationControlType.RadioButton, AutomationProperties.GetControlTypeOverride(rows[1]));
        SidebarTests.Click(window, rows[0]);
        Assert.Contains("Manage Accounts…", panel.GetVisualDescendants().OfType<MenuRow>().Select(r => r.Title));
    }

    [AvaloniaFact(DisplayName = "choosing Light in the menu of the phone applies it and closes the menu")]
    public void ChoosingLightAppliesItAndClosesTheMenu()
    {
        using var window = NarrowHost.Open(390, 844, "accounts=1001:test1001", "script=wait=3");
        OpenMenuFromThePanel(window);
        SidebarTests.Click(window, Row(window, "Appearance"));
        SidebarTests.Click(window, Row(window, "Light"));
        Assert.Null(window.Find("account-menu"));
        Assert.Equal(ThemeMode.Light, window.Launch.Theme);
    }
}
