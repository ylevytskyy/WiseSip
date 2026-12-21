using Avalonia;
using Avalonia.Automation;
using Avalonia.Automation.Peers;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Media.Imaging;
using Avalonia.VisualTree;
using Demo.Core.Design;
using Demo.Core.Kit;
using Demo.Core.L10n;
using Demo.Core.View;
using Demo.Menu;
using Demo.Sidebar;
using Demo.Tests.Look;
using Demo.Tests.Sidebar;
using Xunit;

namespace Demo.Tests.Menu;

/// <summary>
/// The "..." menu, ported from view/menu/__tests__/accountMenu.test.tsx, e2e/menu.spec.ts and e2e/account-menu.spec.ts.
/// </summary>
public class AccountMenuTests
{
    private const string Two = "accounts=1001:test1001,1002:test1002";
    private static readonly string[] Plain = ["accounts=1001:test1001", "script=wait=3", "clock=" + LookStates.Clock, "capture=flat"];

    private static LookWindow OpenTwo(int width = LookHarness.WindowWidth, int height = LookHarness.WindowHeight) =>
        LookHarness.OpenArgs([Two, "theme=dark", "lang=en", "script=wait=3", "clock=" + LookStates.Clock, "capture=flat"], width, height);

    private static void OpenMenu(LookWindow window)
    {
        var sidebar = window.Find("sidebar") ?? throw new InvalidOperationException("no sidebar");
        var button = sidebar.GetVisualDescendants().OfType<Button>().First(b => AutomationProperties.GetName(b) == Strings.T("accountMenuLabel"));
        SidebarTests.Click(window, button);
    }

    private static Control? Menu(LookWindow window) => window.Find("account-menu");

    private static IReadOnlyList<MenuRow> Rows(LookWindow window, string menuId, AutomationControlType kind) =>
        (window.Find(menuId)?.GetVisualDescendants().OfType<MenuRow>() ?? []).Where(r => AutomationProperties.GetControlTypeOverride(r) == kind).ToList();

    private static MenuRow Row(LookWindow window, string title) =>
        window.Window.GetVisualDescendants().OfType<MenuRow>().First(r => r.Title == title);

    private static void Press(LookWindow window, MenuRow row) => SidebarTests.Click(window, row);

    // Raises the request the way the sidebar's button does, for windows too narrow to show the sidebar (the narrow layout is another slice's).
    private static void RequestFromShell(LookWindow window)
    {
        var host = window.Window.GetVisualDescendants().OfType<AccountMenuHost>().First();
        var anchor = new Border { Width = 24, Height = 20, HorizontalAlignment = Avalonia.Layout.HorizontalAlignment.Left, VerticalAlignment = Avalonia.Layout.VerticalAlignment.Top };
        ((Panel)host.Parent!).Children.Insert(0, anchor);
        window.Pump();
        anchor.RaiseEvent(new RoutedEventArgs(AccountCardView.AccountMenuRequestedEvent));
        window.Pump();
    }

    private static string RepoRoot()
    {
        for (var dir = new DirectoryInfo(AppContext.BaseDirectory); dir != null; dir = dir.Parent)
            if (Directory.Exists(Path.Combine(dir.FullName, "specs")) && Directory.Exists(Path.Combine(dir.FullName, "platforms"))) return dir.FullName;
        throw new DirectoryNotFoundException("repository root not found");
    }

    // The share and mean of one region against a reference picture; the actual and diff pictures go to .logs/dotnet-demo.
    private static (double Share, double Mean) Compare(LookWindow window, string state, string region, Region target)
    {
        using var actual = window.Capture();
        using var reference = new Bitmap(Path.Combine(RepoRoot(), "specs", "dotnet-demo", "reference", state + ".png"));
        var masks = System.Text.Json.JsonSerializer.Deserialize<Dictionary<string, List<Region>>>(
            File.ReadAllText(Path.Combine(RepoRoot(), "specs", "dotnet-demo", "reference", "masks.json")),
            new System.Text.Json.JsonSerializerOptions { PropertyNameCaseInsensitive = true })![state];
        var (share, mean, diff) = LookCompare.Measure(actual, reference, target, LookCompare.MasksFor(target, masks));
        var logs = Path.Combine(RepoRoot(), ".logs", "dotnet-demo");
        Directory.CreateDirectory(logs);
        diff.Save(Path.Combine(logs, $"menu-{state}.{region}.diff.png"), PngBitmapEncoderOptions.Default);
        actual.Save(Path.Combine(logs, $"menu-{state}.{region}.actual.png"), PngBitmapEncoderOptions.Default);
        return (share, mean);
    }

    // describe: the account menu (Swift AccountChip menu)
    [AvaloniaFact(DisplayName = "tells when each account registered and for how long, above the actions")]
    public void TellsWhenEachAccountRegistered()
    {
        using var window = OpenTwo();
        OpenMenu(window);
        var lines = SidebarTests.TextsOf(Menu(window)!).Where(x => x.Contains("Registered at")).ToList();
        Assert.Equal(["1001@127.0.0.1: Registered at 07:05:13 for 59 min", "1002@127.0.0.1: Registered at 07:05:13 for 59 min"], lines);
        // above the actions: the first line sits higher than the Manage Accounts row
        var line = Menu(window)!.GetVisualDescendants().OfType<TextBlock>().First(t => t.Text!.Contains("Registered at"));
        var manage = Row(window, Strings.T("menuManageAccounts"));
        Assert.True(line.TranslatePoint(new(0, 0), window.Window)!.Value.Y < manage.TranslatePoint(new(0, 0), window.Window)!.Value.Y);
    }

    [AvaloniaFact(DisplayName = "opens 4 px under the button that asked for it")]
    public void OpensUnderTheButton()
    {
        using var window = OpenTwo();
        var sidebar = window.Find("sidebar")!;
        var button = sidebar.GetVisualDescendants().OfType<Button>().First(b => AutomationProperties.GetName(b) == Strings.T("accountMenuLabel"));
        SidebarTests.Click(window, button);
        var at = button.TranslatePoint(new Point(0, 0), window.Window)!.Value;
        var menu = Menu(window)!.TranslatePoint(new Point(0, 0), window.Window)!.Value;
        Assert.Equal(at.Y + button.Bounds.Height + 4, menu.Y);
        Assert.Equal(Math.Max(8, at.X), menu.X);
    }

    [AvaloniaFact(DisplayName = "unregisters every account from Unregister and closes")]
    public void UnregistersEveryAccountAndCloses()
    {
        using var window = OpenTwo();
        Assert.All(window.Launch.Observer.State.Accounts, a => Assert.IsType<RegistrationState.Registered>(a.Registration));
        OpenMenu(window);
        Press(window, Row(window, "Unregister"));
        Assert.Null(Menu(window));
        LookHarness.PumpUntil(() => window.Launch.Observer.State.Accounts.All(a => a.Registration is not RegistrationState.Registered), "the accounts to go offline");
    }

    [AvaloniaFact(DisplayName = "opens Language in the same panel on a 375 window, with a back row and no flyout")]
    public void OpensLanguageInTheSamePanelOnAPhone()
    {
        using var window = OpenTwo(375, 812);
        RequestFromShell(window);
        Press(window, Row(window, "Language"));
        Assert.Null(window.Find("account-submenu"));
        var texts = SidebarTests.TextsOf(window.Window);
        Assert.Contains("Українська", texts);
        Assert.Contains("Polski", texts);
        // The back row takes the submenu's title; pressing it shows the main rows again.
        Press(window, Row(window, "Language"));
        Assert.Contains(window.Window.GetVisualDescendants().OfType<MenuRow>(), r => r.Title == "Appearance");
        Assert.Contains(window.Window.GetVisualDescendants().OfType<MenuRow>(), r => r.Title == "Unregister");
    }

    [AvaloniaFact(DisplayName = "keeps the account-submenu flyout on a 1200 window")]
    public void KeepsTheFlyoutOnA1200Window()
    {
        using var window = OpenTwo(1200, 800);
        OpenMenu(window);
        Press(window, Row(window, "Language"));
        Assert.Single(window.FindAll("account-submenu"));
    }

    // describe: the "..." menu (menu.spec.ts)
    [AvaloniaFact(DisplayName = "lists Manage Accounts, Appearance, Language and Unregister, and their choices with the Swift titles")]
    public void ListsTheItemsAndTheirChoices()
    {
        using var window = OpenTwo();
        OpenMenu(window);
        Assert.Equal(["Manage Accounts…", "Appearance", "Language", "Unregister"],
            Rows(window, "account-menu", AutomationControlType.MenuItem).Select(r => r.Title));
        Assert.Equal(AutomationControlType.Menu, AutomationProperties.GetControlTypeOverride(Menu(window)!));
        Press(window, Row(window, "Appearance"));
        var themes = Rows(window, "account-submenu", AutomationControlType.RadioButton);
        Assert.Equal(["System", "Light", "Dark"], themes.Select(r => r.Title));
        Assert.Equal([true, false, false], themes.Select(r => r.IsChecked));
        Press(window, Row(window, "Language"));
        var languages = Rows(window, "account-submenu", AutomationControlType.RadioButton);
        Assert.Equal(["System", "English", "Українська", "Polski"], languages.Select(r => r.Title));
        Assert.Equal([true, false, false, false], languages.Select(r => r.IsChecked));
    }

    [AvaloniaFact(DisplayName = "closes on Escape and on a click outside, choosing nothing")]
    public void ClosesOnEscapeAndOnAClickOutside()
    {
        using var window = OpenTwo();
        OpenMenu(window);
        Assert.NotNull(Menu(window));
        window.Window.KeyPress(Key.Escape, RawInputModifiers.None, PhysicalKey.Escape, null);
        window.Window.KeyRelease(Key.Escape, RawInputModifiers.None, PhysicalKey.Escape, null);
        window.Pump();
        Assert.Null(Menu(window));
        OpenMenu(window);
        Assert.NotNull(Menu(window));
        var outside = new Point(700, 400);
        window.Window.MouseDown(outside, MouseButton.Left);
        window.Window.MouseUp(outside, MouseButton.Left);
        window.Pump();
        Assert.Null(Menu(window));
        Assert.Equal(ThemeMode.Dark, window.Launch.Theme);
        Assert.Equal(ThemeChoice.System, window.Launch.ThemeChoice);
    }

    [AvaloniaFact(DisplayName = "Manage Accounts opens the account editor")]
    public void ManageAccountsOpensTheEditor()
    {
        using var window = OpenTwo();
        Assert.Null(window.Launch.Observer.State.AccountEditor);
        OpenMenu(window);
        Press(window, Row(window, "Manage Accounts…"));
        Assert.Null(Menu(window));
        Assert.NotNull(window.Launch.Observer.State.AccountEditor);
    }

    [AvaloniaFact(DisplayName = "Light, chosen in the menu, draws idle-light within 2% and is kept over a reload")]
    public void LightIsChosenDrawnAndKept()
    {
        var storage = new MemoryStorage();
        using (var window = LookHarness.OpenArgs(Plain, storage: storage, systemTheme: () => ThemeMode.Dark, systemLanguages: ["en"]))
        {
            OpenMenu(window);
            Press(window, Row(window, "Appearance"));
            Press(window, Row(window, "Light"));
            Assert.Null(Menu(window));
            Assert.Equal(ThemeMode.Light, window.Launch.Theme);
            window.Window.MouseMove(new Point(600, 700));
            window.Pump();
            var (share, mean) = Compare(window, "idle-light", "sidebar", LookCompare.Sidebar);
            Assert.True(LookCompare.WithinLimits(share, mean), $"idle-light.sidebar after the menu: share {share:0.0000}, mean {mean:0.00}");
        }
        Assert.Equal("light", storage.GetItem("themeMode").GetAwaiter().GetResult());
        using var again = LookHarness.OpenArgs(Plain, storage: storage, systemTheme: () => ThemeMode.Dark, systemLanguages: ["en"]);
        Assert.Equal(ThemeMode.Light, again.Launch.Theme);
        OpenMenu(again);
        Press(again, Row(again, "Appearance"));
        Assert.True(Row(again, "Light").IsChecked);
    }

    [AvaloniaFact(DisplayName = "Українська, chosen in the menu, draws idle-uk within 2% and is kept over a reload")]
    public void UkrainianIsChosenDrawnAndKept()
    {
        var storage = new MemoryStorage();
        using (var window = LookHarness.OpenArgs(Plain, storage: storage, systemTheme: () => ThemeMode.Dark, systemLanguages: ["en"]))
        {
            OpenMenu(window);
            Press(window, Row(window, "Language"));
            Press(window, Row(window, "Українська"));
            Assert.Null(Menu(window));
            Assert.Equal(Language.Uk, window.Launch.Language);
            window.Window.MouseMove(new Point(600, 700));
            window.Pump();
            var (share, mean) = Compare(window, "idle-uk", "sidebar", LookCompare.Sidebar);
            Assert.True(LookCompare.WithinLimits(share, mean), $"idle-uk.sidebar after the menu: share {share:0.0000}, mean {mean:0.00}");
        }
        Assert.Equal("uk", storage.GetItem("appLanguage").GetAwaiter().GetResult());
        Assert.Equal(["appLanguage"], storage.Entries().Select(e => e.Key));
        using var again = LookHarness.OpenArgs(Plain, storage: storage, systemTheme: () => ThemeMode.Dark, systemLanguages: ["en"]);
        Assert.Equal(Language.Uk, again.Launch.Language);
    }

    [AvaloniaFact(DisplayName = "System follows the operating system scheme, also when it changes")]
    public void SystemFollowsTheOperatingSystem()
    {
        ThemeMode? system = ThemeMode.Light;
        using var window = LookHarness.OpenArgs(Plain, systemTheme: () => system, systemLanguages: ["en"]);
        Assert.Equal(ThemeMode.Light, window.Launch.Theme);
        Assert.Equal(Avalonia.Styling.ThemeVariant.Light, Avalonia.Application.Current!.ActualThemeVariant);
        system = ThemeMode.Dark;
        window.Launch.RefreshSystem(); // what the platform's ColorValuesChanged does
        window.Pump();
        Assert.Equal(ThemeMode.Dark, window.Launch.Theme);
        Assert.Equal(Avalonia.Styling.ThemeVariant.Dark, Avalonia.Application.Current!.ActualThemeVariant);
    }

    [AvaloniaFact(DisplayName = "a theme or language in the address wins over the kept one")]
    public void TheAddressWinsOverTheKeptOne()
    {
        var storage = new MemoryStorage();
        using (var window = LookHarness.OpenArgs(Plain, storage: storage, systemTheme: () => ThemeMode.Dark, systemLanguages: ["en"]))
        {
            OpenMenu(window);
            Press(window, Row(window, "Appearance"));
            Press(window, Row(window, "Light"));
            OpenMenu(window);
            Press(window, Row(window, "Language"));
            Press(window, Row(window, "Polski"));
        }
        using (var addressed = LookHarness.OpenArgs([.. Plain, "theme=dark", "lang=en"], storage: storage, systemTheme: () => ThemeMode.Dark, systemLanguages: ["en"]))
        {
            Assert.Equal(ThemeMode.Dark, addressed.Launch.Theme);
            Assert.Equal(Language.En, addressed.Launch.Language);
        }
        using var kept = LookHarness.OpenArgs(Plain, storage: storage, systemTheme: () => ThemeMode.Dark, systemLanguages: ["en"]);
        Assert.Equal(ThemeMode.Light, kept.Launch.Theme);
        Assert.Equal(Language.Pl, kept.Launch.Language);
    }

    // describe: account-menu.spec.ts
    [AvaloniaFact(DisplayName = "the account menu tells when each account registered, and Unregister takes them offline")]
    public void TheMenuTellsAndUnregisterTakesThemOffline()
    {
        using var window = LookHarness.OpenArgs([Two, "theme=dark", "lang=en", "script=wait=2", "clock=" + LookStates.Clock, "capture=flat"]);
        OpenMenu(window);
        var texts = SidebarTests.TextsOf(Menu(window)!);
        Assert.Contains("1001@127.0.0.1: Registered at 07:05:13 for 59 min", texts);
        Assert.Contains("1002@127.0.0.1: Registered at 07:05:13 for 59 min", texts);
        Press(window, Row(window, "Unregister"));
        Assert.Null(Menu(window));
        LookHarness.PumpUntil(() => window.Launch.Observer.State.Log.Any(l => l.Text.Contains("unregistering 1002@127.0.0.1")), "the unregistering log lines");
        Assert.Contains(window.Launch.Observer.State.Log, l => l.Text.Contains("unregistering 1001@127.0.0.1"));
    }

    // describe: the menu draws in every theme and language without a missing-resource brush
    [AvaloniaTheory(DisplayName = "the menu draws with a visible colour in every theme and language")]
    [InlineData("dark", "en")]
    [InlineData("light", "en")]
    [InlineData("dark", "uk")]
    [InlineData("light", "uk")]
    public void TheMenuHasNoTransparentText(string theme, string lang)
    {
        using var window = LookHarness.OpenArgs([Two, "theme=" + theme, "lang=" + lang, "script=wait=3", "clock=" + LookStates.Clock, "capture=flat"]);
        OpenMenu(window);
        Press(window, Row(window, Strings.T("menuLanguage")));
        var menu = window.Find("account-menu")!;
        var blocks = menu.GetVisualDescendants().OfType<TextBlock>().Concat(window.Find("account-submenu")!.GetVisualDescendants().OfType<TextBlock>()).ToList();
        Assert.NotEmpty(blocks);
        Assert.All(blocks, t =>
        {
            var brush = Assert.IsAssignableFrom<Avalonia.Media.ISolidColorBrush>(t.Foreground);
            Assert.True(brush.Color.A > 0 && brush.Opacity > 0, "transparent text: " + t.Text);
        });
    }
}
