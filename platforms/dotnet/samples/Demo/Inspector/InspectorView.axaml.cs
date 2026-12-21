using System.ComponentModel;
using Avalonia;
using Avalonia.Controls;
using Demo.Core.Design;
using Demo.Core.Kit;
using Demo.Core.Model;
using Demo.Core.View;
using Demo.Design;
using Demo.Shell;

namespace Demo.Inspector;

/// <summary>The right panel: the running call in numbers, and everything the phone reported (Swift InspectorView).</summary>
public partial class InspectorView : UserControl
{
    private readonly MediaCardView _media = new();
    private readonly StatsPanelView _stats = new();
    private PhoneModelObserver? _observer;

    public InspectorView()
    {
        InitializeComponent();
        Loc.Instance.PropertyChanged += OnLanguage;
        DetachedFromVisualTree += (_, _) => Loc.Instance.PropertyChanged -= OnLanguage;
        AttachedToVisualTree += (_, _) =>
        {
            Loc.Instance.PropertyChanged -= OnLanguage;
            Loc.Instance.PropertyChanged += OnLanguage;
            Refresh();
        };
    }

    protected override void OnPropertyChanged(AvaloniaPropertyChangedEventArgs change)
    {
        base.OnPropertyChanged(change);
        if (change.Property == ShellState.IsNarrowProperty && Title is not null)
            Title.Margin = new Thickness(0, change.GetNewValue<bool>() ? 0 : Tokens.TitleBarInset - 26, 0, 0);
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

    private void OnLanguage(object? sender, PropertyChangedEventArgs e) => Refresh();

    private void Refresh()
    {
        if (_observer is null) return;
        var state = _observer.State;
        // Swift: the cards of a call while the stage's call is answered; before the first poll, and for a preview call, they show dashes.
        if (ViewStates.IsCallActive(state.Call))
        {
            _stats.Update(state.Stats ?? new StatsView([], null, null), state.Call.Status is CallState.Active { Video: true });
            Cards.Content = _stats;
        }
        else
        {
            _media.Update(state.Dialer.SyntheticSource);
            Cards.Content = _media;
        }
        Log.Actions = _observer.Actions;
        Log.Show(state.Log);
    }
}
