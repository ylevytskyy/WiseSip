using Avalonia;
using Avalonia.Automation;
using Avalonia.Automation.Peers;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Layout;
using Avalonia.Media;
using Demo.Core.Design;
using Demo.Core.Kit;
using Demo.Core.L10n;
using Demo.Core.View;
using Demo.Design;
using Demo.Launch;

namespace Demo.Menu;

/// <summary>
/// The menu of the sidebar's "..." button (AccountMenu.tsx): the registered-at lines, Manage Accounts, the Appearance and Language
/// pickers and Unregister, as the rows of a macOS context menu. On a wide window a picker opens as a flyout beside its row (to the
/// left when there is no room on the right); on a phone (no room on either side) it replaces the rows in the same panel, under a back row.
/// </summary>
public partial class AccountMenuView : UserControl
{
    public const double PanelWidth = 224;
    private const double Overlap = 2;

    private enum Sub { None, Appearance, Language }

    private IReadOnlyList<AccountView> _accounts = [];
    private AppLaunch? _launch;
    private IActions? _actions;
    private Point _anchor;
    private Action _close = () => { };
    private Sub _sub = Sub.None;
    private MenuPanel? _main;
    private MenuPanel? _flyout;
    private MenuRow? _appearanceRow, _languageRow;
    private double _left;
    private bool _flip;
    private bool _inline;

    public AccountMenuView() => InitializeComponent();

    /// <param name="anchor">Window coordinates of the button's left edge and bottom (the menu goes 4 px under it); call before the view is shown.</param>
    public void Open(IReadOnlyList<AccountView> accounts, AppLaunch launch, IActions actions, Point anchor, Action close)
    {
        _accounts = accounts;
        _launch = launch;
        _actions = actions;
        _anchor = anchor;
        _close = close;
    }

    // The window width is known once the view is laid out; the panels are placed then.
    protected override void OnSizeChanged(SizeChangedEventArgs e)
    {
        base.OnSizeChanged(e);
        if (e.WidthChanged) Place(e.NewSize.Width);
    }

    private void Place(double screen)
    {
        _left = Math.Max(8, Math.Min(_anchor.X, screen - PanelWidth - 8));
        // The flyout goes right of the menu, or left when the window has no room for it.
        _flip = _left + PanelWidth * 2 > screen;
        // A phone has no room on either side: the submenu replaces the panel's rows instead of flying out.
        _inline = screen < 2 * PanelWidth + 16;
        _sub = Sub.None;
        Build();
    }

    private void Build()
    {
        Layer.Children.Clear();
        _flyout = null;
        _appearanceRow = _languageRow = null;
        _main = new MenuPanel("account-menu", Strings.T("accountMenuLabel"));
        Canvas.SetLeft(_main, _left);
        Canvas.SetTop(_main, _anchor.Y);
        Layer.Children.Add(_main);
        FillMain();
        if (_sub != Sub.None && !_inline) ShowFlyout();
    }

    private void FillMain()
    {
        var main = _main!;
        main.Items.Children.Clear();
        if (_sub != Sub.None && _inline)
        {
            main.Items.Children.Add(new MenuRow(Strings.T(_sub == Sub.Appearance ? "menuAppearance" : "menuLanguage"), MenuRowKind.Back) { Pressed = () => Set(Sub.None) });
            main.Items.Children.Add(new MenuDivider());
            foreach (var row in Choices()) main.Items.Children.Add(row);
            return;
        }
        var lines = _accounts.Where(a => a.Registration is RegistrationState.Registered && a.RegisteredAt is not null).ToList();
        foreach (var a in lines)
        {
            var expires = ((RegistrationState.Registered)a.Registration).Expires;
            main.Items.Children.Add(new MenuInfoLine(a.Label + ": " + Strings.T("accountRegisteredStatus", a.RegisteredAt!, expires / 60)));
        }
        if (lines.Count > 0) main.Items.Children.Add(new MenuDivider());
        main.Items.Children.Add(new MenuRow(Strings.T("menuManageAccounts"), MenuRowKind.Item) { Hovered = () => Set(Sub.None), Pressed = () => Choose(_actions!.OpenAccountEditor) });
        main.Items.Children.Add(new MenuDivider());
        _appearanceRow = new MenuRow(Strings.T("menuAppearance"), MenuRowKind.Submenu) { Hovered = () => HoverSub(Sub.Appearance), Pressed = () => Set(Sub.Appearance) };
        _languageRow = new MenuRow(Strings.T("menuLanguage"), MenuRowKind.Submenu) { Hovered = () => HoverSub(Sub.Language), Pressed = () => Set(Sub.Language) };
        main.Items.Children.Add(_appearanceRow);
        main.Items.Children.Add(_languageRow);
        main.Items.Children.Add(new MenuDivider());
        main.Items.Children.Add(new MenuRow(Strings.T("accountUnregisterAction"), MenuRowKind.Item) { Hovered = () => Set(Sub.None), Pressed = () => Choose(_actions!.Unregister) });
    }

    // A pointer resting on a picker row opens its flyout; in the one-panel layout rows would swap under the pointer, so only a press opens it.
    private void HoverSub(Sub sub)
    {
        if (!_inline) Set(sub);
    }

    private void Set(Sub sub)
    {
        if (_sub == sub) return;
        _sub = sub;
        if (_inline)
        {
            FillMain();
            return;
        }
        if (_flyout is not null) Layer.Children.Remove(_flyout);
        _flyout = null;
        if (_appearanceRow is not null) _appearanceRow.IsOpen = sub == Sub.Appearance;
        if (_languageRow is not null) _languageRow.IsOpen = sub == Sub.Language;
        if (sub != Sub.None) ShowFlyout();
    }

    private void ShowFlyout()
    {
        var row = _sub == Sub.Appearance ? _appearanceRow : _languageRow;
        if (row is null || _main is null) return;
        _main.UpdateLayout();
        // The flyout's top is its row's top within the panel (the border and padding are part of the offset).
        var top = row.TranslatePoint(new Point(0, 0), _main)?.Y ?? 0;
        _flyout = new MenuPanel("account-submenu", Strings.T(_sub == Sub.Appearance ? "menuAppearance" : "menuLanguage"));
        Canvas.SetLeft(_flyout, _flip ? _left - (PanelWidth - Overlap) : _left + PanelWidth - Overlap);
        Canvas.SetTop(_flyout, _anchor.Y + top);
        foreach (var item in Choices()) _flyout.Items.Children.Add(item);
        Layer.Children.Add(_flyout);
    }

    // The radio rows of the open picker; choosing one applies it and closes the menu.
    private IEnumerable<MenuRow> Choices()
    {
        if (_sub == Sub.Appearance)
        {
            foreach (var mode in Settings.ThemeModes)
            {
                var key = mode switch { ThemeChoice.Light => "appearanceLight", ThemeChoice.Dark => "appearanceDark", _ => "appearanceSystem" };
                var chosen = mode;
                yield return new MenuRow(Strings.T(key), MenuRowKind.Radio) { IsChecked = _launch!.ThemeChoice == mode, Pressed = () => Choose(() => _launch.SetTheme(chosen)) };
            }
        }
        else
        {
            foreach (var language in Settings.AppLanguages)
            {
                var chosen = language.Id;
                yield return new MenuRow(language.Title ?? Strings.T("languageSystem"), MenuRowKind.Radio) { IsChecked = _launch!.LanguageChoice == language.Id, Pressed = () => Choose(() => _launch.SetLanguage(chosen)) };
            }
        }
    }

    private void Choose(Action done)
    {
        done();
        _close();
    }
}

/// <summary>What a row is: the aria role and the glyphs it carries.</summary>
public enum MenuRowKind { Item, Submenu, Radio, Back }

/// <summary>
/// One row of a macOS context menu (AccountMenu.tsx Row): a 14 px check column, the title, a chevron for a submenu; under the pointer
/// (or while its submenu is open) it takes the accent and white text. Pressing is a pointer release inside the row.
/// </summary>
public class MenuRow : Border
{
    private static readonly IBrush Accent = new SolidColorBrush(Color.FromRgb(0x0a, 0x62, 0xd8));

    private readonly AppText _text;
    private readonly Icon? _leading;
    private readonly Icon? _trailing;
    private bool _open;
    private bool _pressed;

    public MenuRow(string title, MenuRowKind kind)
    {
        Title = title;
        Kind = kind;
        MinHeight = 24;
        Padding = new Thickness(6, 3);
        CornerRadius = new CornerRadius(5);
        Background = Brushes.Transparent;
        _text = new AppText { Text = title, Size = 13, Lines = 1, VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(4, 0, 0, 0) };
        var grid = new Grid { ColumnDefinitions = new ColumnDefinitions("14,*,Auto"), VerticalAlignment = VerticalAlignment.Center };
        // The glyph column is decoration (aria-hidden): a check for the chosen radio, a chevron to go back.
        _leading = kind == MenuRowKind.Back ? new Icon { Symbol = "chevron.left", Size = 11, HorizontalAlignment = HorizontalAlignment.Center } : new Icon { Symbol = "checkmark", Size = 11, HorizontalAlignment = HorizontalAlignment.Center, IsVisible = false };
        grid.Children.Add(_leading);
        Grid.SetColumn(_text, 1);
        grid.Children.Add(_text);
        if (kind == MenuRowKind.Submenu)
        {
            _trailing = new Icon { Symbol = "chevron.right", Size = 10, Margin = new Thickness(4, 0, 0, 0), VerticalAlignment = VerticalAlignment.Center };
            Grid.SetColumn(_trailing, 2);
            grid.Children.Add(_trailing);
        }
        Child = grid;
        AutomationProperties.SetName(this, title);
        AutomationProperties.SetControlTypeOverride(this, kind == MenuRowKind.Radio ? AutomationControlType.RadioButton : AutomationControlType.MenuItem);
        Paint();
    }

    public string Title { get; }

    public MenuRowKind Kind { get; }

    public Action? Pressed { get; init; }

    public Action? Hovered { get; init; }

    /// <summary>The check mark of a chosen radio row (aria-checked).</summary>
    public bool IsChecked
    {
        get => _leading is { } l && Kind == MenuRowKind.Radio && l.IsVisible;
        init
        {
            if (_leading is not null && Kind == MenuRowKind.Radio) _leading.IsVisible = value;
        }
    }

    /// <summary>Its submenu is open: the row stays lit (aria-expanded).</summary>
    public bool IsOpen
    {
        get => _open;
        set
        {
            _open = value;
            Paint();
        }
    }

    protected override void OnPointerEntered(PointerEventArgs e)
    {
        base.OnPointerEntered(e);
        Paint();
        Hovered?.Invoke();
    }

    protected override void OnPointerExited(PointerEventArgs e)
    {
        base.OnPointerExited(e);
        _pressed = false;
        Paint();
    }

    protected override void OnPointerPressed(PointerPressedEventArgs e)
    {
        base.OnPointerPressed(e);
        if (e.GetCurrentPoint(this).Properties.IsLeftButtonPressed) _pressed = true;
        e.Handled = true;
    }

    protected override void OnPointerReleased(PointerReleasedEventArgs e)
    {
        base.OnPointerReleased(e);
        var was = _pressed;
        _pressed = false;
        e.Handled = true;
        if (was && Bounds.Contains(e.GetPosition(Parent as Visual))) Pressed?.Invoke();
    }

    private void Paint()
    {
        var lit = IsPointerOver || _open;
        Background = lit ? Accent : Brushes.Transparent;
        foreach (var control in new Control?[] { _leading, _trailing, _text })
        {
            if (control is null) continue;
            AvaloniaProperty property = control is Icon ? Icon.ForegroundProperty : TextBlock.ForegroundProperty;
            if (lit) control.SetValue(property, Brushes.White);
            else control.ClearValue(property);
        }
    }
}

/// <summary>A line a menu only tells: greyed, not a button (a disabled macOS menu item); it wraps at three lines instead of widening the menu.</summary>
public sealed class MenuInfoLine : Border
{
    public MenuInfoLine(string text)
    {
        MinHeight = 24;
        Padding = new Thickness(24, 3, 6, 3);
        Child = new AppText { Text = text, Size = 13, Tone = AppTextTone.Secondary, Lines = 3, VerticalAlignment = VerticalAlignment.Center };
    }
}

/// <summary>A 1 px hairline with 4 px above and below and 6 px at the sides.</summary>
public sealed class MenuDivider : Border
{
    public MenuDivider()
    {
        Height = 1;
        Margin = new Thickness(6, 4);
        this.Bind(BackgroundProperty, this.GetResourceObservable("Brush.Hairline"));
    }
}

/// <summary>
/// A menu panel (AccountMenu.tsx Panel): 224 wide, padding 5, radius 10, a 1 px outline, a soft shadow. The translucent fill and the
/// outline are separate layers because Avalonia's Border stops its fill under its border.
/// </summary>
public sealed class MenuPanel : Panel
{
    private readonly Border _fill = new() { CornerRadius = new CornerRadius(10), IsHitTestVisible = true };
    private readonly Border _outline = new() { CornerRadius = new CornerRadius(10), BorderThickness = new Thickness(1), IsHitTestVisible = false };

    public MenuPanel(string id, string label)
    {
        Width = AccountMenuView.PanelWidth;
        Items = new StackPanel { Margin = new Thickness(6) };
        Children.Add(_fill);
        Children.Add(_outline);
        Children.Add(Items);
        AutomationProperties.SetAutomationId(this, id);
        AutomationProperties.SetName(this, label);
        AutomationProperties.SetControlTypeOverride(this, AutomationControlType.Menu);
        ActualThemeVariantChanged += (_, _) => Shadow();
        AttachedToVisualTree += (_, _) => Shadow();
    }

    public StackPanel Items { get; }

    private Color? Colour(string key) => this.TryFindResource(key, ActualThemeVariant, out var value) && value is Color c ? c : null;

    // The colours come from the theme dictionaries of AccountMenuView: read again when the scheme changes.
    private void Shadow()
    {
        if (Colour("Menu.Fill") is { } fill) _fill.Background = new SolidColorBrush(fill);
        if (Colour("Menu.Outline") is { } outline) _outline.BorderBrush = new SolidColorBrush(outline);
        if (Colour("Menu.Shadow") is { } shadow) _fill.BoxShadow = new BoxShadows(new BoxShadow { OffsetY = 10, Blur = 30, Color = shadow });
    }
}
