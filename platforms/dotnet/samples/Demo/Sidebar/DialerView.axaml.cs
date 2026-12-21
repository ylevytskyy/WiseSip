using System.ComponentModel;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Controls.Documents;
using Avalonia.Data;
using Avalonia.Input;
using Avalonia.Layout;
using Avalonia.Media;
using Demo.Core.Design;
using Demo.Core.Model;
using Demo.Core.View;
using Demo.Core.L10n;
using Demo.Design;
using Demo.Shell;

namespace Demo.Sidebar;

/// <summary>
/// Swift DialerView, the idle part: the number line (a TextBox that edits through SetTarget, Return places a video call), the keypad
/// (TypeKey), the backspace and the Video and Audio buttons (Call). The From picker and the tones header are another slice's.
/// </summary>
public partial class DialerView : UserControl
{
    private PhoneModelObserver? _observer;
    private bool _echo;

    public DialerView()
    {
        InitializeComponent();
        CallButtons.Children.Add(new CallButton("dialerVideo", "dialerVideoCallAccessibility", "video.fill", filled: true, () => Place(true)));
        var audio = new CallButton("dialerAudio", "dialerAudioCallAccessibility", "phone.fill", filled: false, () => Place(false));
        Grid.SetColumn(audio, 2);
        CallButtons.Children.Add(audio);
        Pad.KeyPressed += (_, e) => _observer?.Actions.TypeKey(e.Key);
        Backspace.Click += (_, _) => _observer?.Actions.Backspace();
        Target.PropertyChanged += OnTargetChanged;
        Target.KeyDown += OnTargetKeyDown;
        // A TextBox does not follow the TextBlock rules of AppText: the same face is applied here.
        Face(13);
        AttachedToVisualTree += (_, _) =>
        {
            Loc.Instance.PropertyChanged -= OnLanguage;
            Loc.Instance.PropertyChanged += OnLanguage;
            Refresh();
        };
        DetachedFromVisualTree += (_, _) => Loc.Instance.PropertyChanged -= OnLanguage;
    }

    private void OnLanguage(object? sender, PropertyChangedEventArgs e) => Refresh();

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

    // The text the user edits is one call of SetTarget; the state's echo of it is not sent back.
    private void OnTargetChanged(object? sender, AvaloniaPropertyChangedEventArgs e)
    {
        if (e.Property != TextBox.TextProperty || _echo || _observer is null) return;
        var text = Target.Text ?? "";
        if (text != _observer.State.Dialer.Target) _observer.Actions.SetTarget(text);
    }

    private void OnTargetKeyDown(object? sender, KeyEventArgs e)
    {
        if (e.Key != Key.Enter) return;
        Place(true);
        e.Handled = true;
    }

    // A call from the sidebar panel hands the window to the stage (Shell.tsx narrowActions.call).
    private void Place(bool video)
    {
        // Closing the panel detaches this view and clears its model, so the call is placed from the one held here.
        var observer = _observer;
        ShellState.Close(this);
        observer?.Actions.Call(video);
    }

    private void Refresh()
    {
        if (_observer is null) return;
        var dialer = _observer.State.Dialer;
        var inCall = ViewStates.IsCallActive(_observer.State.Call);
        var big = inCall ? dialer.SentDigits != "" : dialer.Target != "";
        // In a call the line is the digits sent, or a hint that the keys send tones (a text, not an input).
        Target.IsVisible = !inCall;
        Tones.IsVisible = inCall;
        if (inCall)
        {
            Tones.Text = dialer.SentDigits != "" ? dialer.SentDigits : Strings.T("dialerKeysSendTones");
            Tones.Size = big ? 22 : 16;
            Tones.Tone = big ? AppTextTone.Primary : AppTextTone.Secondary;
        }
        Face(big ? 22 : 13);
        if ((Target.Text ?? "") != dialer.Target)
        {
            _echo = true;
            Target.Text = dialer.Target;
            _echo = false;
        }
        Backspace.IsVisible = !inCall && dialer.Target != "";
        var canCall = dialer.CanCall && dialer.Target.Trim() != "";
        CallButtons.Opacity = canCall ? 1 : 0.45;
        CallButtons.IsHitTestVisible = canCall;
    }

    // font({ size, weight: 'medium', rounded: true }) of the TS TextInput, with the AppText measured rules.
    private void Face(double size)
    {
        Target.FontSize = size;
        Target.FontWeight = AppTextMetrics.WeightOf(Tokens.Weight.Medium);
        TextElement.SetFontVariations(Target, FontVariationSettings.Parse("opsz=" + AppTextMetrics.OpticalSize(size).ToString(System.Globalization.CultureInfo.InvariantCulture)));
        Target.LetterSpacing = AppTextMetrics.SpacingCorrection(size, Tokens.Weight.Medium);
        Target.LineHeight = AppTextMetrics.LineHeight(size);
    }

    /// <summary>The Video or Audio button: 36 high, a pill, green filled or green at 0.16 (Dialer.tsx CallButton).</summary>
    private sealed class CallButton : PressableScale
    {
        public CallButton(string titleKey, string labelKey, string symbol, bool filled, Action onPress)
        {
            Height = 36;
            CornerRadius = new CornerRadius(18);
            var icon = new Icon { Symbol = symbol, Size = 10, VerticalAlignment = VerticalAlignment.Center };
            var title = new AppText { Size = 13, Weight = Tokens.Weight.Semibold, VerticalAlignment = VerticalAlignment.Center };
            title.Bind(TextBlock.TextProperty, new Binding($"[{titleKey}]") { Source = Loc.Instance, Mode = BindingMode.OneWay });
            this.Bind(AutomationProperties.NameProperty, new Binding($"[{labelKey}]") { Source = Loc.Instance, Mode = BindingMode.OneWay });
            if (filled)
            {
                this.Bind(BackgroundProperty, this.GetResourceObservable("Brush.Green"));
                icon.Foreground = Brushes.White;
                title.Foreground = Brushes.White;
            }
            else
            {
                ThemeTint.Bind(this, BackgroundProperty, "Green", 0.16);
                ThemeTint.BindBrush(icon, Icon.ForegroundProperty, "Green");
                ThemeTint.BindBrush(title, AppText.ForegroundProperty, "Green");
            }
            Content = new StackPanel
            {
                Orientation = Orientation.Horizontal, Spacing = 6, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center,
                Children = { icon, title },
            };
            Click += (_, _) => onPress();
        }
    }
}
