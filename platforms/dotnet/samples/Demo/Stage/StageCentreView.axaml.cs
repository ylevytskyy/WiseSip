using Avalonia;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Demo.Core.Design;
using Demo.Core.Kit;
using Demo.Core.Model;
using Demo.Core.View;
using Demo.Core.View.Layout;
using Demo.Core.View.Stage;
using Demo.Design;
using Demo.Design.Controls;
using Demo.Shell;
using LayoutPanel = Demo.Core.View.Layout.Panel;

namespace Demo.Stage;

/// <summary>
/// What the middle of the stage shows for the focus call (Swift StageView.centre, AudioCallView.tsx): the idle hero with its chips and
/// the last call's card, the far end as a face while it rings or until its first picture, or the hold notice. The content is rebuilt
/// only when what it shows changes; the loudness halo moves in place.
/// </summary>
public partial class StageCentreView : UserControl
{
    private PhoneModelObserver? _observer;
    private HeroSize _hero = HeroSize.Full;
    private string? _shown;
    private Border? _halo;
    private LastCallCardView? _last;
    private StackPanel? _idle;

    public StageCentreView()
    {
        InitializeComponent();
        StageFollow.State(this, o =>
        {
            _observer = o;
            Refresh();
        });
    }

    /// <summary>How much of the hero the room allows (StageLayout.HeroSizeFor); set by the stage.</summary>
    public HeroSize Hero
    {
        get => _hero;
        set
        {
            if (_hero == value) return;
            _hero = value;
            Refresh();
        }
    }

    protected override void OnPropertyChanged(AvaloniaPropertyChangedEventArgs change)
    {
        base.OnPropertyChanged(change);
        if (change.Property == ShellState.IsNarrowProperty || change.Property == Surface.IsFlatProperty) Refresh();
    }

    private void Refresh()
    {
        if (_observer is null) return;
        var state = _observer.State;
        var call = state.Call;
        var narrow = ShellState.GetIsNarrow(this);
        var flat = Surface.GetIsFlat(this);
        var peer = call.Peer ?? "?";
        var level = call.RemoteLevel;
        string key;
        Func<Control?> build;
        switch (call.Status)
        {
            case CallState.Idle:
                key = $"idle {state.IsRegistered} {narrow} {state.Recents.Records.Count > 0}";
                build = () => IdleHero(state.IsRegistered, narrow, state.Recents.Records.Count > 0);
                break;
            case CallState.Dialing:
            case CallState.RingingOut:
                var ringingOut = call.Status is CallState.RingingOut;
                key = $"ring {ringingOut} {peer} {_hero}";
                build = () => PeerHero(peer, true, 0, ringingOut ? "stageRinging" : "stageCalling");
                break;
            case CallState.Active { Held: var held, RemoteHeld: var remoteHeld } when held || remoteHeld:
                key = $"hold {held} {flat}";
                build = () => HoldNotice(held, flat);
                break;
            case CallState.Active { Video: false }:
                key = $"audio {peer} {_hero}";
                build = () => PeerHero(peer, false, level, "stageAudioCall");
                break;
            case CallState.Active when !call.HasRemotePicture:
                key = $"wait {peer} {_hero}";
                build = () => PeerHero(peer, false, 0, "stageWaitingForVideo");
                break;
            default:
                key = "none";
                build = () => null;
                break;
        }
        if (key != _shown)
        {
            _shown = key;
            _halo = null;
            _idle = null;
            Host.Children.Clear();
            if (build() is { } content) Host.Children.Add(content);
        }
        if (_halo is not null) Halo(_halo, level);
        if (_idle is not null && _last is not null) _last.IsVisible = state.Recents.Records.Count > 0;
    }

    // No call: what the phone can do, and how the last call went (Swift IdleHero).
    private Control IdleHero(bool registered, bool narrow, bool hasLast)
    {
        var column = new StackPanel { Spacing = 14, MaxWidth = 520, HorizontalAlignment = narrow ? HorizontalAlignment.Stretch : HorizontalAlignment.Center };
        column.Children.Add(new BrandMark { Size = 72, HorizontalAlignment = HorizontalAlignment.Center });
        var title = new AppText { Size = 26, Weight = Tokens.Weight.Bold, Rounded = true, TextAlignment = TextAlignment.Center, HorizontalAlignment = HorizontalAlignment.Center };
        StageFollow.Text(title, TextBlock.TextProperty, registered ? "stageIdleReadyTitle" : "stageIdleUnregisteredTitle");
        column.Children.Add(title);
        var subtitle = new AppText { Size = 14, Tone = AppTextTone.Secondary, TextAlignment = TextAlignment.Center, HorizontalAlignment = HorizontalAlignment.Center };
        StageFollow.Text(subtitle, TextBlock.TextProperty, registered ? "stageIdleReadySubtitle" : "stageIdleUnregisteredSubtitle");
        column.Children.Add(subtitle);
        // An empty phone has nowhere obvious to start: on the narrow layout a button opens the sidebar's sign-in card.
        if (!registered && narrow)
        {
            var signIn = new PrimaryButton { HorizontalAlignment = HorizontalAlignment.Center };
            StageFollow.Text(signIn, PrimaryButton.TitleProperty, "stageIdleSignInButton");
            signIn.Click += (_, _) => ShellState.Toggle(this, LayoutPanel.Sidebar);
            column.Children.Add(signIn);
        }
        var chips = new CenteredWrapPanel { HorizontalAlignment = HorizontalAlignment.Center, ItemSpacing = Tokens.Spacing.Xs, LineSpacing = Tokens.Spacing.Xs, Margin = new Thickness(0, 2, 0, 0) };
        Avalonia.Automation.AutomationProperties.SetAutomationId(chips, "idle-chips");
        foreach (var (name, symbol, tint) in new (string, string, string?)[]
                 {
                     ("stageChipH264Video", "video.fill", "Cyan"), ("stageChipG711Audio", "waveform", "Violet"), ("stageChipHold", "pause.fill", null),
                     ("stageChipDtmf", "circle.grid.3x3.fill", null), ("stageChipTransport", "network", null),
                 })
        {
            var chip = new Chip { Symbol = symbol, Tint = tint };
            StageFollow.Text(chip, Chip.TextProperty, name);
            chips.Children.Add(chip);
        }
        column.Children.Add(chips);
        // The card is the notices slice's (it reads the last call from the state); empty until there is a last call.
        _last = new LastCallCardView { IsVisible = hasLast };
        column.Children.Add(_last);
        _idle = column;
        return column;
    }

    // The far end as a face: while it rings, in an audio call, and until its first picture (Swift PeerHero).
    private Control PeerHero(string rawPeer, bool ringing, double level, string captionKey)
    {
        var peer = new Peer(rawPeer);
        var avatar = _hero == HeroSize.Full ? 112 : 64;
        var column = new StackPanel { Spacing = 14, HorizontalAlignment = HorizontalAlignment.Center };
        if (_hero != HeroSize.Text)
        {
            var room = _hero == HeroSize.Full ? 220 : 96;
            var stack = new Grid { Width = room, Height = room };
            if (ringing)
            {
                var rings = new PulseRings { Size = avatar, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center };
                rings.Bind(PulseRings.ColorProperty, rings.GetResourceObservable("Color.Cyan"));
                stack.Children.Add(rings);
            }
            _halo = new Border { Width = avatar, Height = avatar, CornerRadius = new CornerRadius(avatar / 2.0), HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center, RenderTransformOrigin = RelativePoint.Center, IsHitTestVisible = false };
            ThemeTint.Bind(_halo, Border.BackgroundProperty, "Green", 0.35);
            Halo(_halo, level);
            stack.Children.Add(_halo);
            stack.Children.Add(new Avatar { Peer = rawPeer, Size = avatar, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center });
            column.Children.Add(stack);
        }
        column.Children.Add(new AppText { Text = peer.Name, Size = _hero == HeroSize.Full ? 28 : 22, Weight = Tokens.Weight.Bold, Rounded = true, Lines = 1, HorizontalAlignment = HorizontalAlignment.Center });
        if (peer.Address != peer.Name)
            column.Children.Add(new AppText { Text = peer.Address, Size = 13, Tone = AppTextTone.Secondary, Lines = 1, HorizontalAlignment = HorizontalAlignment.Center });
        var caption = new AppText { Size = 14, Weight = Tokens.Weight.Medium, Tone = AppTextTone.Secondary, HorizontalAlignment = HorizontalAlignment.Center };
        StageFollow.Text(caption, TextBlock.TextProperty, captionKey);
        column.Children.Add(caption);
        return column;
    }

    // The loudness halo: scale 1 + min(1, level * 2.2) * 0.38, drawn only while there is any sound.
    private static void Halo(Border halo, double level)
    {
        var scale = 1 + Math.Min(1, level * 2.2) * 0.38;
        halo.RenderTransform = new ScaleTransform(scale, scale);
        halo.Opacity = level > 0 ? 1 : 0;
    }

    // The call is on hold, here (local) or at the far end (Swift HoldNotice). A flat capture draws the labels black (no vibrancy).
    private static Control HoldNotice(bool local, bool flat)
    {
        var column = new StackPanel { Spacing = 10 };
        var disc = new Icon { Size = 52, Symbol = "pause.circle.fill", HorizontalAlignment = HorizontalAlignment.Center };
        ThemeTint.BindBrush(disc, Icon.ForegroundProperty, "Amber");
        column.Children.Add(disc);
        var title = new AppText { Size = 22, Weight = Tokens.Weight.Bold, Rounded = true, TextAlignment = TextAlignment.Center, HorizontalAlignment = HorizontalAlignment.Center };
        StageFollow.Text(title, TextBlock.TextProperty, local ? "stageHoldLocalTitle" : "stageHoldRemoteTitle");
        var subtitle = new AppText { Size = 13, Tone = AppTextTone.Secondary, TextAlignment = TextAlignment.Center, HorizontalAlignment = HorizontalAlignment.Center };
        StageFollow.Text(subtitle, TextBlock.TextProperty, local ? "stageHoldLocalSubtitle" : "stageHoldRemoteSubtitle");
        if (flat)
        {
            title.Foreground = Brushes.Black;
            subtitle.Foreground = Brushes.Black;
        }
        column.Children.Add(title);
        column.Children.Add(subtitle);
        return new StageGlass { Radius = 22, HorizontalAlignment = HorizontalAlignment.Center, Content = new Border { Padding = new Thickness(28, 22), Child = column } };
    }
}
