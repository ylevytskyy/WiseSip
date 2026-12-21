using System.ComponentModel;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using Demo.Core.Design;
using Demo.Core.Model;
using Demo.Core.View;
using Demo.Design;

namespace Demo.Sidebar;

/// <summary>
/// The Call from picker of Dialer.tsx: shown with two or more accounts; a press opens the list, a choice is one SetDialFrom call
/// and closes it. The list closes for good when fewer than two accounts are left (so it does not reopen when one comes back).
/// </summary>
public partial class CallFromPicker : UserControl
{
    private PhoneModelObserver? _observer;
    private IReadOnlyList<AccountView> _shown = [];
    private string? _shownFrom;
    private bool _picking;

    public CallFromPicker()
    {
        InitializeComponent();
        ThemeTint.BindBrush(ListFill, Border.BackgroundProperty, "ControlFill");
        ThemeTint.BindBrush(ListOutline, Border.BorderBrushProperty, "Hairline");
        Chosen.Click += (_, _) =>
        {
            _picking = !_picking;
            Refresh();
        };
    }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (_observer is not null) _observer.PropertyChanged -= OnChanged;
        _observer = DataContext as PhoneModelObserver;
        if (_observer is not null) _observer.PropertyChanged += OnChanged;
        Refresh();
    }

    private void OnChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(PhoneModelObserver.State)) Refresh();
    }

    private void Refresh()
    {
        if (_observer is null) return;
        var state = _observer.State;
        var accounts = state.Accounts;
        var many = accounts.Count >= 2;
        // The list closes for good when fewer than two accounts are left.
        if (!many) _picking = false;
        IsVisible = many;
        if (!many) return;
        var from = accounts.FirstOrDefault(a => a.Id == state.Dialer.FromAccountId) ?? accounts[0];
        ChosenLabel.Text = from.Label;
        List.IsVisible = _picking;
        if (_picking && (_shownFrom != from.Id || !_shown.SequenceEqual(accounts))) Rebuild(accounts, from.Id);
    }

    // Rows are rebuilt only when the accounts or the choice changed, so a press is not lost to a rebuild between its down and up.
    private void Rebuild(IReadOnlyList<AccountView> accounts, string fromId)
    {
        _shown = accounts;
        _shownFrom = fromId;
        ListRows.Children.Clear();
        foreach (var account in accounts)
        {
            var row = new PressableScale { Padding = new Thickness(8, 5) };
            AutomationProperties.SetName(row, account.Label);
            var mark = new Panel { Width = 12, VerticalAlignment = VerticalAlignment.Center };
            if (account.Id == fromId) mark.Children.Add(new Icon { Symbol = "checkmark", Size = 11, HorizontalAlignment = HorizontalAlignment.Center });
            var label = new AppText { Text = account.Label, Size = 13, Weight = Tokens.Weight.Medium, Lines = 1, VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(6, 0, 0, 0) };
            var grid = new Grid { ColumnDefinitions = new ColumnDefinitions("Auto,*") };
            Grid.SetColumn(label, 1);
            grid.Children.Add(mark);
            grid.Children.Add(label);
            row.Content = grid;
            var id = account.Id;
            row.Click += (_, _) =>
            {
                _picking = false;
                Refresh();
                _observer?.Actions.SetDialFrom(id);
            };
            ListRows.Children.Add(row);
        }
    }
}
