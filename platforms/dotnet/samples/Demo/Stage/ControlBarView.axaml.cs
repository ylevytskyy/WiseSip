using System.ComponentModel;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Styling;
using Demo.Core.Design;
using Demo.Core.L10n;
using Demo.Core.Model;
using Demo.Core.View;
using Demo.Design;
using Demo.Shell;
using CallState = Demo.Core.Kit.CallState;

namespace Demo.Stage;

/// <summary>
/// ControlBar.tsx: the call's buttons, floating at the bottom of the stage, and the keypad above them while it is open (Swift
/// ControlBar). The keypad closes when the call stops being active; a new bar starts closed, as the TS state does.
/// </summary>
public partial class ControlBarView : UserControl
{
    private PhoneModelObserver? _observer;
    private bool _showKeypad;
    private bool _wasActive = true;
    private TopLevel? _top;

    public ControlBarView()
    {
        InitializeComponent();
        Pad.KeyPressed += (_, e) => _observer?.Actions.TypeKey(e.Key);
        StageFollow.State(this, o =>
        {
            _observer = o;
            Refresh();
        });
        AttachedToVisualTree += (_, _) =>
        {
            Loc.Instance.PropertyChanged -= OnLanguage;
            Loc.Instance.PropertyChanged += OnLanguage;
            _top = TopLevel.GetTopLevel(this);
            if (_top is not null) _top.PropertyChanged += OnTopLevelChanged;
            Apply();
            Refresh();
        };
        DetachedFromVisualTree += (_, _) =>
        {
            Loc.Instance.PropertyChanged -= OnLanguage;
            if (_top is not null) _top.PropertyChanged -= OnTopLevelChanged;
            _top = null;
        };
    }

    protected override void OnPropertyChanged(AvaloniaPropertyChangedEventArgs change)
    {
        base.OnPropertyChanged(change);
        if (change.Property == Surface.IsFlatProperty) Apply();
    }

    private void OnLanguage(object? sender, PropertyChangedEventArgs e) => Refresh();

    private void OnTopLevelChanged(object? sender, AvaloniaPropertyChangedEventArgs e)
    {
        if (e.Property == TopLevel.ClientSizeProperty) Refresh();
    }

    /// <summary>A phone narrower than 380 pt: the buttons sit closer so that the bar fits (ControlBar.tsx compact).</summary>
    private bool Compact => _top is { } top && top.ClientSize.Width < 380;

    /// <summary>Capture effect: cacheDisplay drops shadows, so a flat capture has none (0 8px 36px rgba(0,0,0,0.35)).</summary>
    private void Apply() =>
        Shadow.BoxShadow = Surface.GetIsFlat(this) ? default : BoxShadows.Parse("0 8 36 0 #59000000");

    private void Refresh()
    {
        if (_observer is null) return;
        var call = _observer.State.Call;
        var active = ViewStates.IsCallActive(call);
        var video = call.Status is CallState.Active { Video: true };
        var held = call.Status is CallState.Active { Held: true };
        var actions = _observer.Actions;
        // Swift: .onChange(of: active) { if !active { showKeypad = false } }.
        if (_wasActive != active)
        {
            _wasActive = active;
            if (!active) _showKeypad = false;
        }
        var keypadOpen = _showKeypad && active;

        var sent = _observer.State.Dialer.SentDigits;
        Panel.IsVisible = keypadOpen;
        Tones.Size = sent == "" ? 13 : 20;
        Tones.Tone = sent == "" ? AppTextTone.StageSecondary : AppTextTone.Stage;
        Tones.Text = sent == "" ? Strings.T("stageControlSendTones") : sent.Length > 16 ? sent[^16..] : sent;

        var compact = Compact;
        Bar.Spacing = compact ? 6 : 14;
        Bar.Margin = new Thickness(compact ? 12 : 18, 12, compact ? 12 : 18, 9);
        // The buttons are made once and updated in place, as React keeps its elements: a press that spans the call clock's tick
        // (every second) must still click.
        EnsureButtons();
        _mute!.Update(call.Muted ? "mic.slash.fill" : "mic.fill", Strings.T(call.Muted ? "stageControlUnmute" : "stageControlMute"), call.Muted, false, compact, false);
        _camera!.IsVisible = !active || video;
        _camera.Update(call.CameraEnabled ? "video.fill" : "video.slash.fill", Strings.T(call.CameraEnabled ? "stageControlStopVideo" : "stageControlStartVideo"), !call.CameraEnabled, false, compact, false);
        _hold!.Update(held ? "play.fill" : "pause.fill", Strings.T(held ? "stageControlResume" : "stageControlHold"), held, !active, compact, false);
        _keypad!.Update("circle.grid.3x3.fill", Strings.T("stageControlKeypad"), keypadOpen, !active, compact, keypadOpen);
        _end!.Update("phone.down.fill", Strings.T(active ? "stageControlEnd" : "stageControlCancel"), false, false, compact, false);
    }

    private ControlButton? _mute, _camera, _hold, _keypad, _end;

    private void EnsureButtons()
    {
        if (_mute is not null) return;
        _mute = new ControlButton(null, false) { OnPress = () => _observer?.Actions.ToggleMute() };
        _camera = new ControlButton(null, false) { OnPress = () => _observer?.Actions.ToggleCamera() };
        _hold = new ControlButton(null, false) { OnPress = () => _observer?.Actions.ToggleHold() };
        _keypad = new ControlButton(null, false)
        {
            OnPress = () =>
            {
                _showKeypad = !_showKeypad;
                Refresh();
            },
        };
        var divider = new Border { Width = 1, Height = 46, VerticalAlignment = VerticalAlignment.Top };
        ThemeTint.BindBrush(divider, Border.BackgroundProperty, "Hairline");
        _end = new ControlButton("Red", true) { OnPress = () => _observer?.Actions.HangUp() };
        foreach (var child in new Control[] { _mute, _camera, _hold, _keypad, divider, _end }) Bar.Children.Add(child);
    }
}

/// <summary>
/// One round button with its label under it (ControlBar.tsx ControlButton, Swift ControlButton). Made once; <see cref="Update"/> sets
/// what the state changes (the symbol and words, the inverted contrast, the disabled look, the expanded flag).
/// </summary>
internal sealed class ControlButton : PressableScale
{
    private readonly string? _fill;
    private readonly Border _disc = new() { Height = 46, CornerRadius = new CornerRadius(23), HorizontalAlignment = HorizontalAlignment.Center };
    private readonly Icon _icon = new() { Size = 22, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center };
    private readonly AppText _text = new() { Size = 10, Weight = Tokens.Weight.Medium, Tone = AppTextTone.StageSecondary, Lines = 1, HorizontalAlignment = HorizontalAlignment.Center };
    private readonly List<IDisposable> _bindings = [];
    private bool _isOn;

    /// <param name="fill">A palette name: the disc is this colour and the glyph white.</param>
    /// <param name="wide">The end button: its disc is 66 wide, not 46.</param>
    public ControlButton(string? fill, bool wide)
    {
        _fill = fill;
        ActualThemeVariantChanged += (_, _) => Apply();
        VerticalAlignment = VerticalAlignment.Top;
        _disc.Width = wide ? 66 : 46;
        _disc.Child = _icon;
        Content = new StackPanel { Spacing = 5, HorizontalAlignment = HorizontalAlignment.Center, Children = { _disc, _text } };
        Click += (_, _) => OnPress?.Invoke();
    }

    public Action? OnPress { get; init; }

    /// <param name="isOn">Drawn with inverted contrast when the switch is engaged.</param>
    /// <param name="compact">The bar of a phone narrower than 380 pt: the least width of a button is 44, not 54.</param>
    /// <param name="expanded">A button that opens a panel: whether it is open (the pseudo-class :expanded, the TS aria-expanded).</param>
    public void Update(string symbol, string label, bool isOn, bool disabled, bool compact, bool expanded)
    {
        AutomationProperties.SetName(this, label);
        _icon.Symbol = symbol;
        _text.Text = label;
        PseudoClasses.Set(":expanded", expanded);
        MinWidth = compact ? 44 : 54;
        IsEnabled = !disabled;
        Opacity = disabled ? 0.35 : 1;
        if (_isOn != isOn || _bindings.Count == 0)
        {
            _isOn = isOn;
            Apply();
        }
    }

    private void Apply()
    {
        foreach (var binding in _bindings) binding.Dispose();
        _bindings.Clear();
        var light = ActualThemeVariant == ThemeVariant.Light;
        if (_fill is { } fill)
        {
            _bindings.Add(ThemeTint.Bind(_disc, Border.BackgroundProperty, fill));
            _icon.Foreground = Brushes.White;
        }
        else if (_isOn)
        {
            _disc.Background = light ? new SolidColorBrush(Color.FromArgb(217, 0, 0, 0)) : Brushes.White; // rgba(0,0,0,0.85) / white
            _icon.Foreground = light ? Brushes.White : Brushes.Black;
        }
        else
        {
            _bindings.Add(ThemeTint.BindBrush(_disc, Border.BackgroundProperty, "ControlFill"));
            _bindings.Add(ThemeTint.BindBrush(_icon, Icon.ForegroundProperty, "Primary"));
        }
    }
}
