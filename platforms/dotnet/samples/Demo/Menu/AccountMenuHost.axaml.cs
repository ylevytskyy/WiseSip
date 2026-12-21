using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Media;
using Avalonia.VisualTree;
using Demo.Core.L10n;
using Demo.Core.Model;
using Demo.Sidebar;

namespace Demo.Menu;

/// <summary>
/// Shows the account menu when a view below the window raises <see cref="AccountCardView.AccountMenuRequestedEvent"/> (the sidebar's
/// "..." button): the menu opens 4 px under the button, and closes on Escape or on a press outside it, choosing nothing.
/// </summary>
public partial class AccountMenuHost : UserControl
{
    private TopLevel? _top;

    public AccountMenuHost() => InitializeComponent();

    /// <summary>The menu is showing.</summary>
    public bool IsOpen => Layer.Children.Count > 0;

    protected override void OnAttachedToVisualTree(VisualTreeAttachmentEventArgs e)
    {
        base.OnAttachedToVisualTree(e);
        _top = TopLevel.GetTopLevel(this);
        _top?.AddHandler(AccountCardView.AccountMenuRequestedEvent, OnRequested);
        _top?.AddHandler(KeyDownEvent, OnKeyDown, RoutingStrategies.Tunnel);
    }

    protected override void OnDetachedFromVisualTree(VisualTreeAttachmentEventArgs e)
    {
        base.OnDetachedFromVisualTree(e);
        _top?.RemoveHandler(AccountCardView.AccountMenuRequestedEvent, OnRequested);
        _top?.RemoveHandler(KeyDownEvent, OnKeyDown);
        _top = null;
        Close();
    }

    private void OnRequested(object? sender, RoutedEventArgs e)
    {
        // RaiseEvent makes the view that raised the request the Source, not the button inside it: the anchor is its "..." button.
        if (e.Source is not Control source || DataContext is not PhoneModelObserver observer || (_top as MainWindow)?.Launch is not { } launch) return;
        var button = source.GetSelfAndVisualDescendants().OfType<Button>().FirstOrDefault(b => AutomationProperties.GetName(b) == Strings.T("accountMenuLabel")) ?? source;
        var corner = button.TranslatePoint(new Point(0, 0), this);
        if (corner is null) return;
        Close();
        // A press outside the menu closes it; the scrim catches what the menu's panels do not.
        var scrim = new Border { Background = Brushes.Transparent };
        scrim.PointerPressed += (_, args) =>
        {
            args.Handled = true;
            Close();
        };
        Layer.Children.Add(scrim);
        var menu = new AccountMenuView();
        menu.Open(observer.State.Accounts, launch, observer.Actions, new Point(corner.Value.X, corner.Value.Y + button.Bounds.Height + 4), Close);
        Layer.Children.Add(menu);
    }

    private void OnKeyDown(object? sender, KeyEventArgs e)
    {
        if (e.Key != Key.Escape || !IsOpen) return;
        e.Handled = true;
        Close();
    }

    private void Close() => Layer.Children.Clear();
}
