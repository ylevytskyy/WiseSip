using Avalonia;
using Avalonia.Controls;
using Avalonia.Data;
using Avalonia.Interactivity;
using Avalonia.Layout;
using Avalonia.Media;
using Demo.Core.Design;
using Demo.Core.Kit;
using Demo.Core.Model;
using Demo.Core.View;
using Demo.Design;
using Demo.Mvvm;

namespace Demo.Sidebar;

/// <summary>
/// Swift AccountChip: the accounts with their registration under an Accounts title. The "..." button raises
/// <see cref="AccountMenuRequestedEvent"/> (bubbling). RaiseEvent makes this card the Source, not the button (the second constructor
/// argument is not what a handler sees); the menu host finds the "..." button inside the Source to anchor below it. The menu is another slice's.
/// </summary>
public partial class AccountCardView : UserControl
{
    public static readonly RoutedEvent<RoutedEventArgs> AccountMenuRequestedEvent =
        RoutedEvent.Register<AccountCardView, RoutedEventArgs>(nameof(AccountMenuRequested), RoutingStrategies.Bubble);

    private readonly SyncedList<AccountView, string> _accounts = new(a => a.Id);
    private IDisposable? _follow;

    public AccountCardView()
    {
        InitializeComponent();
        Rows.ItemsSource = _accounts.Items;
        MenuButton.Click += (_, _) => RaiseEvent(new RoutedEventArgs(AccountMenuRequestedEvent, MenuButton));
    }

    public event EventHandler<RoutedEventArgs> AccountMenuRequested
    {
        add => AddHandler(AccountMenuRequestedEvent, value);
        remove => RemoveHandler(AccountMenuRequestedEvent, value);
    }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        _follow?.Dispose();
        _follow = DataContext is PhoneModelObserver observer
            ? _accounts.Follow(observer, nameof(PhoneModelObserver.State), () => observer.State.Accounts)
            : null;
    }
}

/// <summary>Swift RegistrationBadge: a coloured dot and word in a capsule tinted 0.13 with the colour (green online, amber connecting, red failed, gray offline).</summary>
public class RegistrationBadge : Border
{
    public static readonly StyledProperty<RegistrationState?> RegistrationProperty = AvaloniaProperty.Register<RegistrationBadge, RegistrationState?>(nameof(Registration));
    private static readonly StyledProperty<Color> AccentProperty = AvaloniaProperty.Register<RegistrationBadge, Color>("Accent");

    private readonly Border _dot = new() { Width = 7, Height = 7, CornerRadius = new CornerRadius(3.5), VerticalAlignment = VerticalAlignment.Center };
    private readonly AppText _text = new() { Size = 11, Weight = Tokens.Weight.Semibold, Lines = 1, VerticalAlignment = VerticalAlignment.Center };

    static RegistrationBadge()
    {
        RegistrationProperty.Changed.AddClassHandler<RegistrationBadge>((b, _) => b.Apply());
        AccentProperty.Changed.AddClassHandler<RegistrationBadge>((b, _) => b.Paint());
    }

    public RegistrationBadge()
    {
        Padding = new Thickness(Tokens.Spacing.Sm, Tokens.Spacing.Xxs);
        CornerRadius = new CornerRadius(999);
        HorizontalAlignment = HorizontalAlignment.Left;
        Child = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 5, Children = { _dot, _text } };
        Apply();
    }

    public RegistrationState? Registration { get => GetValue(RegistrationProperty); set => SetValue(RegistrationProperty, value); }

    private void Apply()
    {
        var (color, key) = Registration switch
        {
            RegistrationState.Registered => ("Green", "registrationOnline"),
            RegistrationState.Registering => ("Amber", "registrationConnecting"),
            RegistrationState.Failed => ("Red", "registrationFailed"),
            _ => ("Gray", "registrationOffline"),
        };
        this.Bind(AccentProperty, this.GetResourceObservable("Color." + color));
        _text.Bind(TextBlock.TextProperty, new Binding($"[{key}]") { Source = Loc.Instance, Mode = BindingMode.OneWay });
    }

    private void Paint()
    {
        var color = GetValue(AccentProperty);
        Background = new SolidColorBrush(ThemeTint.WithOpacity(color, 0.13));
        _dot.Background = new SolidColorBrush(color);
        _dot.BoxShadow = new BoxShadows(new BoxShadow { Blur = 3, Color = ThemeTint.WithOpacity(color, 0.8) });
        _text.Foreground = new SolidColorBrush(color);
    }
}
