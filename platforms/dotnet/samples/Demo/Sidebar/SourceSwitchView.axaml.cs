using System.ComponentModel;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Styling;
using Demo.Core.Model;
using Demo.Core.View;
using Demo.Design;
using Demo.Shell;

namespace Demo.Sidebar;

/// <summary>Camera and microphone, or the test pattern (SourceSwitch.tsx); a segment click is one SetSyntheticSource call.</summary>
public partial class SourceSwitchView : UserControl
{
    private PhoneModelObserver? _observer;

    public SourceSwitchView()
    {
        InitializeComponent();
        ThemeTint.Bind(Frame, Border.BackgroundProperty, "ControlFill", 0.6);
        ThemeTint.Bind(CameraLabel, AppText.ForegroundProperty, "Secondary", 0.78);
        ThemeTint.Bind(PatternLabel, AppText.ForegroundProperty, "Secondary", 0.78);
        Camera.Click += (_, _) => _observer?.Actions.SetSyntheticSource(false);
        Pattern.Click += (_, _) => _observer?.Actions.SetSyntheticSource(true);
        ActualThemeVariantChanged += (_, _) => Refresh();
        this.GetObservable(ShellState.IsNarrowProperty).Subscribe(new Narrow(this));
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

    // The control is 239 wide in the three-pane window and as wide as its column on a phone.
    private void SetNarrow(bool narrow)
    {
        Frame.Width = narrow ? double.NaN : 239;
        Frame.HorizontalAlignment = narrow ? HorizontalAlignment.Stretch : HorizontalAlignment.Left;
    }

    private void Refresh()
    {
        if (_observer is null) return;
        var state = _observer.State;
        var enabled = state.Dialer.CanChangeSource && ViewStates.IsCallIdle(state.Call);
        Camera.IsEnabled = Pattern.IsEnabled = enabled;
        // Selected segment: rgb(86,87,93) in the dark scheme, white in the light one.
        IBrush selected = new SolidColorBrush(ActualThemeVariant == ThemeVariant.Light ? Color.FromRgb(255, 255, 255) : Color.FromRgb(86, 87, 93));
        Camera.Background = state.Dialer.SyntheticSource ? Brushes.Transparent : selected;
        Pattern.Background = state.Dialer.SyntheticSource ? selected : Brushes.Transparent;
    }

    private sealed class Narrow(SourceSwitchView owner) : IObserver<bool>
    {
        public void OnNext(bool value) => owner.SetNarrow(value);

        public void OnError(Exception error) { }

        public void OnCompleted() { }
    }
}
