using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using Demo.Core.L10n;
using Demo.Tests.Look;
using Xunit;

namespace Demo.Tests.Sidebar;

public class SidebarTests
{
    internal static IReadOnlyList<string> TextsOf(Control root) =>
        root.GetVisualDescendants().Select(v => v switch { TextBox box => box.Text, TextBlock block => block.Text, _ => null })
            .Where(t => !string.IsNullOrEmpty(t)).Select(t => t!).ToList();

    internal static void Click(LookWindow window, Control control)
    {
        var at = control.TranslatePoint(new Point(control.Bounds.Width / 2, control.Bounds.Height / 2), window.Window)
                 ?? throw new InvalidOperationException("the control is not in the window");
        window.Window.MouseDown(at, MouseButton.Left);
        window.Window.MouseUp(at, MouseButton.Left);
        window.Pump();
    }

    internal static Control Named(LookWindow window, string name) =>
        window.Window.GetVisualDescendants().OfType<Control>().FirstOrDefault(c => AutomationProperties.GetName(c) == name)
        ?? throw new InvalidOperationException("no control named " + name);

    // describe: sidebar
    [AvaloniaFact(DisplayName = "the account card always lists the accounts under an Accounts title")]
    public void AccountCardListsAccounts()
    {
        using var window = LookHarness.Open("idle");
        var sidebar = window.Find("sidebar") ?? throw new InvalidOperationException("no sidebar");
        var texts = TextsOf(sidebar);
        Assert.Contains("Accounts", texts);
        Assert.Contains("1001@127.0.0.1", texts);
        Assert.Contains("1001 · UDP", texts);
    }

    // describe: dialer (Dialer.tsx)
    [AvaloniaFact(DisplayName = "the keypad types into the number line through the actions")]
    public void KeypadTypesIntoTheNumberLine()
    {
        using var window = LookHarness.Open("idle");
        Click(window, Named(window, "5"));
        Click(window, Named(window, "#"));
        Assert.Equal("5#", window.Launch.Observer.State.Dialer.Target);
        var line = Named(window, Strings.T("dialerTargetPlaceholder"));
        Assert.Equal("5#", Assert.IsType<TextBox>(line).Text);
    }

    [AvaloniaFact(DisplayName = "Video and Audio look disabled while the call cannot be placed and enabled once it can")]
    public void CallButtonsLookDisabledUntilACallCanBePlaced()
    {
        using var window = LookHarness.Open("idle");
        Assert.False(window.Launch.Observer.State.Dialer.CanCall && window.Launch.Observer.State.Dialer.Target.Trim() != "");
        var buttons = window.Find("dial-buttons") ?? throw new InvalidOperationException("no call buttons");
        Assert.Equal(0.45, buttons.Opacity);
        Assert.False(buttons.IsHitTestVisible);
        Click(window, Named(window, "1"));
        Assert.Equal(1.0, buttons.Opacity);
        Assert.True(buttons.IsHitTestVisible);
    }
}
