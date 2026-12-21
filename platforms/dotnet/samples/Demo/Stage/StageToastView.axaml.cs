using System.ComponentModel;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Demo.Core.L10n;
using Demo.Core.Model;
using Demo.Core.View;
using Demo.Design;

namespace Demo.Stage;

/// <summary>
/// A short notice under the pane toggles; the model takes it away after 4 s (StageToast.tsx). With a PhoneModelObserver as DataContext
/// it follows State.Toast; without one, Toast is set by hand. Inert to the pointer, announced politely to a screen reader.
/// </summary>
public partial class StageToastView : UserControl
{
    public static readonly StyledProperty<ToastView?> ToastProperty = AvaloniaProperty.Register<StageToastView, ToastView?>(nameof(Toast));

    private PhoneModelObserver? _observer;

    static StageToastView() => ToastProperty.Changed.AddClassHandler<StageToastView>((v, _) => v.Refresh());

    public StageToastView()
    {
        InitializeComponent();
        AttachedToVisualTree += (_, _) =>
        {
            Loc.Instance.PropertyChanged -= OnLanguage;
            Loc.Instance.PropertyChanged += OnLanguage;
            Refresh();
        };
        DetachedFromVisualTree += (_, _) => Loc.Instance.PropertyChanged -= OnLanguage;
    }

    public ToastView? Toast { get => GetValue(ToastProperty); set => SetValue(ToastProperty, value); }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (_observer is not null) _observer.PropertyChanged -= OnChanged;
        _observer = DataContext as PhoneModelObserver;
        if (_observer is not null)
        {
            _observer.PropertyChanged += OnChanged;
            Toast = _observer.State.Toast;
        }
    }

    private void OnChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(PhoneModelObserver.State) && _observer is not null) Toast = _observer.State.Toast;
    }

    private void OnLanguage(object? sender, PropertyChangedEventArgs e) => Refresh();

    private void Refresh()
    {
        var toast = Toast;
        Layer.IsVisible = toast is not null;
        if (toast is null) return;
        var words = Strings.T(toast.Key, toast.Args.Cast<object>().ToArray());
        Words.Text = words;
        Glyph.Symbol = toast.Symbol;
        AutomationProperties.SetName(Alert, words);
    }
}
