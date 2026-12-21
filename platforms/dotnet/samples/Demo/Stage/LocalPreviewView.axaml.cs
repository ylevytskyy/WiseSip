using System.ComponentModel;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Demo.Core.L10n;
using Demo.Design;
using Demo.Core.Model;
using Demo.Shell;

namespace Demo.Stage;

/// <summary>
/// LocalPreview.tsx: what this side sends, small, in the corner (Swift SelfView): the "You" tile. 176 by 132, on a phone about 60 %.
/// The web has no camera picture, so it shows the test-pattern placeholder (or "Camera off").
/// </summary>
public partial class LocalPreviewView : UserControl
{
    private PhoneModelObserver? _observer;

    public LocalPreviewView()
    {
        InitializeComponent();
        StageFollow.Text(this, AutomationProperties.NameProperty, "stageSelfAccessibility");
        StageFollow.State(this, o =>
        {
            _observer = o;
            Refresh();
        });
        AttachedToVisualTree += (_, _) =>
        {
            Loc.Instance.PropertyChanged -= OnLanguage;
            Loc.Instance.PropertyChanged += OnLanguage;
            Refresh();
        };
        DetachedFromVisualTree += (_, _) => Loc.Instance.PropertyChanged -= OnLanguage;
    }

    protected override void OnPropertyChanged(AvaloniaPropertyChangedEventArgs change)
    {
        base.OnPropertyChanged(change);
        if (change.Property == ShellState.IsNarrowProperty) Refresh();
    }

    private void OnLanguage(object? sender, PropertyChangedEventArgs e) => Refresh();

    private void Refresh()
    {
        var narrow = ShellState.GetIsNarrow(this);
        Width = narrow ? 106 : 176;
        Height = narrow ? 79 : 132;
        if (_observer is null) return;
        var call = _observer.State.Call;
        // Camera picture (native) first, then the test-pattern placeholder, then camera off.
        var (symbol, key) = call.SyntheticCall ? ("circle.grid.3x3.fill", "stageSelfTestPattern") : !call.CameraEnabled ? ("video.slash.fill", "stageSelfCameraOff") : (null, null);
        Placeholder.IsVisible = symbol is not null;
        if (symbol is null) return;
        Glyph.Symbol = symbol;
        Caption.Text = Strings.T(key!);
    }
}
