using System.ComponentModel;
using Avalonia;
using Avalonia.Controls;
using Demo.Core.Design;
using Demo.Core.Model;
using Demo.Design;
using Demo.Shell;

namespace Demo.Sidebar;

/// <summary>
/// Sidebar.tsx: the signed-in column (accounts, source switch, dialer, recents, gap 14, recents taking the rest) while an account
/// is registered, else the sign-in card and its footer note. The room for the traffic lights above the brand row exists only in the
/// three-pane window (40; 14 when narrow). The column is rebuilt only when the registered flag or the narrow flag turns over.
/// </summary>
public partial class SidebarView : UserControl
{
    private PhoneModelObserver? _observer;
    private bool? _registered;
    private bool _narrowMounted;

    public SidebarView()
    {
        InitializeComponent();
        this.GetObservable(ShellState.IsNarrowProperty).Subscribe(new Narrow(this));
    }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (_observer is not null) _observer.PropertyChanged -= OnChanged;
        _observer = DataContext as PhoneModelObserver;
        if (_observer is not null) _observer.PropertyChanged += OnChanged;
        Mount();
    }

    private void OnChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(PhoneModelObserver.State)) Mount();
    }

    private void SetNarrow(bool narrow)
    {
        Frame.Padding = new Thickness(Tokens.Spacing.Lg, narrow ? 14 : Tokens.TitleBarInset, Tokens.Spacing.Lg, 14);
        Mount();
    }

    private void Mount()
    {
        var registered = _observer?.State.IsRegistered;
        var narrow = ShellState.GetIsNarrow(this);
        if (registered is null || (registered == _registered && narrow == _narrowMounted)) return;
        _registered = registered;
        _narrowMounted = narrow;
        Body.Children.Clear();
        if (registered == true)
        {
            var column = new Grid { RowDefinitions = new RowDefinitions("Auto,Auto,Auto,*") };
            Add(column, new AccountCardView(), 0, 0);
            Add(column, new SourceSwitchView(), 1, 14);
            Add(column, new DialerView(), 2, 14);
            Add(column, new RecentsView(), 3, 14);
            // On a phone the column is taller than the panel (landscape, the keyboard): it scrolls (Sidebar.tsx narrow ScrollView).
            Body.Children.Add(narrow ? new ScrollViewer { Content = column } : column);
        }
        else
        {
            var note = new AppText { Size = 10, Tone = AppTextTone.Tertiary, Margin = new Thickness(0, 14, 0, 0) };
            note.Bind(TextBlock.TextProperty, new Avalonia.Data.Binding("[sidebarFooterNote]") { Source = Loc.Instance, Mode = Avalonia.Data.BindingMode.OneWay });
            Body.Children.Add(new ScrollViewer { Content = new StackPanel { Children = { new SignInCardView(), note } } });
        }
    }

    private static void Add(Grid grid, Control view, int row, double top)
    {
        view.Margin = new Thickness(0, top, 0, 0);
        Grid.SetRow(view, row);
        grid.Children.Add(view);
    }

    private sealed class Narrow(SidebarView owner) : IObserver<bool>
    {
        public void OnNext(bool value) => owner.SetNarrow(value);

        public void OnError(Exception error) { }

        public void OnCompleted() { }
    }
}
