using System.ComponentModel;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Styling;
using Demo.Core;
using Demo.Core.Design;
using Demo.Core.L10n;
using Demo.Core.Model;
using Demo.Core.View;
using Demo.Design;
using Demo.Design.Controls;
using CorePeer = Demo.Core.Kit.Peer;

namespace Demo.Stage;

/// <summary>
/// IncomingOverlay.tsx (Swift IncomingCallOverlay): a ringing call turns the whole window to it, the panes under it dimmed and
/// blocked. Flat capture (dark theme only): the thin material as cacheDisplay draws it, a grey at 40 %; by default no grey (the web
/// has a backdrop blur there, which Avalonia does not draw here). The stage tint at 0.35 lies on top. Draws nothing when no call rings.
/// </summary>
public partial class IncomingOverlayView : UserControl
{
    private PhoneModelObserver? _observer;
    private string _signature = "";

    public IncomingOverlayView()
    {
        InitializeComponent();
        StageFollow.State(this, o =>
        {
            _observer = o;
            Refresh();
        });
        ActualThemeVariantChanged += (_, _) => Refresh();
        AttachedToVisualTree += (_, _) =>
        {
            Loc.Instance.PropertyChanged -= OnLanguage;
            Loc.Instance.PropertyChanged += OnLanguage;
        };
        DetachedFromVisualTree += (_, _) => Loc.Instance.PropertyChanged -= OnLanguage;
    }

    private void OnLanguage(object? sender, PropertyChangedEventArgs e)
    {
        _signature = "";
        Refresh();
    }

    protected override void OnPropertyChanged(AvaloniaPropertyChangedEventArgs change)
    {
        base.OnPropertyChanged(change);
        if (change.Property == Surface.IsFlatProperty) Refresh();
    }

    private void Refresh()
    {
        if (_observer is null) return;
        var row = _observer.State.Call.Rows.FirstOrDefault(r => r.Phase == CallPhase.Incoming);
        var flat = Surface.GetIsFlat(this);
        var dark = ActualThemeVariant != ThemeVariant.Light;
        var signature = row is null ? "none" : $"{row.Id}|{row.Peer}|{row.AccountLabel}|{row.Video}|{flat}|{dark}";
        if (signature == _signature) return;
        _signature = signature;
        Layer.IsVisible = row is not null;
        Layer.Child = null;
        if (row is null) return;
        // rgba(41,41,41,0.4) in a flat dark capture; transparent otherwise (still catches the pointer).
        Layer.Background = flat && dark ? new SolidColorBrush(Color.FromArgb(102, 41, 41, 41)) : Brushes.Transparent;
        var tint = new Border { IsHitTestVisible = false };
        ThemeTint.Bind(tint, Border.BackgroundProperty, "Stage", 0.35);
        Layer.Child = new Grid { Children = { tint, Column(row) } };
    }

    private Control Column(global::Demo.Core.View.CallRowView row)
    {
        var peer = new CorePeer(row.Peer);
        var rings = new PulseRings { Size = 120 };
        rings.Bind(PulseRings.ColorProperty, rings.GetResourceObservable("Color.Green"));
        var face = new Grid
        {
            Width = 240, Height = 230,
            Children = { rings, new Avatar { Peer = row.Peer, Size = 120, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center } },
        };
        var column = new StackPanel { Spacing = Tokens.Spacing.Md, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(40) };
        column.Children.Add(face);
        column.Children.Add(new AppText { Text = peer.Name, Size = 32, Weight = Tokens.Weight.Bold, Rounded = true, Lines = 1, HorizontalAlignment = HorizontalAlignment.Center, Margin = new Thickness(0, 0, 0, -2) });
        if (peer.Address != peer.Name)
            column.Children.Add(new AppText { Text = peer.Address, Size = 14, Tone = AppTextTone.Secondary, Lines = 1, HorizontalAlignment = HorizontalAlignment.Center });
        column.Children.Add(new AppText { Text = Strings.T("stageIncomingToAccount", row.AccountLabel), Size = 13, Weight = Tokens.Weight.Medium, Tone = AppTextTone.Secondary, Lines = 1, HorizontalAlignment = HorizontalAlignment.Center });
        var kind = new Icon { Symbol = row.Video ? "video.fill" : "phone.fill", Size = 17, VerticalAlignment = VerticalAlignment.Center };
        ThemeTint.BindBrush(kind, Icon.ForegroundProperty, "Secondary");
        column.Children.Add(new StackPanel
        {
            Orientation = Orientation.Horizontal, Spacing = 7, HorizontalAlignment = HorizontalAlignment.Center,
            Children =
            {
                kind,
                new AppText { Text = Strings.T(row.Video ? "stageIncomingVideoCall" : "stageIncomingAudioCall"), Size = 14, Weight = Tokens.Weight.Medium, Tone = AppTextTone.Secondary, VerticalAlignment = VerticalAlignment.Center },
            },
        });
        column.Children.Add(new StackPanel
        {
            Orientation = Orientation.Horizontal, Spacing = 30, Margin = new Thickness(0, 22, 0, 0), HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Top,
            Children =
            {
                Answer("phone.down.fill", Strings.T("stageIncomingDecline"), "Red", 1, () => _observer?.Actions.Decline(row.Id)),
                Answer("phone.fill", Strings.T("stageIncomingAudioOnly"), "Green", 0.65, () => _observer?.Actions.Answer(row.Id, false)),
                Answer("video.fill", Strings.T("stageIncomingAnswer"), "Green", 1, () => _observer?.Actions.Answer(row.Id, true)),
            },
        });
        return column;
    }

    private static Control Answer(string symbol, string label, string tint, double opacity, Action press)
    {
        var disc = new Border
        {
            Width = 66, Height = 46, CornerRadius = new CornerRadius(23), HorizontalAlignment = HorizontalAlignment.Center,
            Child = new Icon { Symbol = symbol, Size = 22, Foreground = Brushes.White, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center },
        };
        ThemeTint.Bind(disc, Border.BackgroundProperty, tint, opacity);
        var button = new PressableScale
        {
            Content = new StackPanel
            {
                MinWidth = 54, Spacing = 5,
                Children = { disc, new AppText { Text = label, Size = 10, Weight = Tokens.Weight.Medium, Tone = AppTextTone.StageSecondary, Lines = 1, HorizontalAlignment = HorizontalAlignment.Center } },
            },
        };
        AutomationProperties.SetName(button, label);
        button.Click += (_, _) => press();
        return button;
    }
}
