using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Demo.Core;
using Demo.Core.Design;
using Demo.Core.L10n;
using Demo.Core.View;
using Demo.Core.View.Stage;
using Demo.Design;
using Demo.Shell;
using CorePeer = Demo.Core.Kit.Peer;
using Row = Demo.Core.View.CallRowView;

namespace Demo.Stage;

/// <summary>
/// CallRow.tsx: one call of one account as a card, with the buttons the board allows for it (Swift CallRowView). <see cref="Show"/>
/// updates it in place, so a row ticking its clock every second keeps its buttons (hover, a press under way).
/// </summary>
public partial class CallRowView : UserControl
{
    private string? _shape;
    private readonly List<RowButton> _buttons = [];

    public CallRowView() => InitializeComponent();

    public Row? Row { get; private set; }

    public void Show(Row row, IActions actions)
    {
        Row = row;
        var peer = new CorePeer(row.Peer);
        Face.Peer = row.Peer;
        PeerName.Text = peer.Name;
        Account.Text = row.AccountLabel;
        Clock.IsVisible = row.ElapsedSeconds is not null;
        Clock.Text = row.ElapsedSeconds is { } seconds ? StageClock.FormatClock(seconds) : null;
        var (key, tone) = CallChips.StatusChip(row);
        Status.Text = Strings.T(key);
        Status.Tint = tone.ToString();

        // The buttons change only when the set of actions (or the words on them) does.
        var shape = string.Join(',', row.Actions) + "|" + row.Phase + "|" + Strings.T("stageControlHold");
        if (shape != _shape)
        {
            _shape = shape;
            foreach (var button in _buttons) Right.Children.Remove(button);
            _buttons.Clear();
            foreach (var action in row.Actions)
            {
                var button = ButtonFor(action, row);
                _buttons.Add(button);
                Right.Children.Add(button);
            }
        }
        for (var i = 0; i < _buttons.Count; i++)
        {
            var action = row.Actions[i];
            _buttons[i].OnPress = () => Perform(action, row, actions);
        }
    }

    private static RowButton ButtonFor(CallAction action, Row row) => action switch
    {
        CallAction.Answer => new RowButton("phone.fill", Strings.T("stageIncomingAnswer"), "Green"),
        CallAction.Decline => new RowButton("phone.down.fill", Strings.T("stageIncomingDecline"), "Red"),
        CallAction.Hold => new RowButton("pause.fill", Strings.T("stageControlHold"), null),
        CallAction.Resume => new RowButton("play.fill", Strings.T("stageControlResume"), null),
        CallAction.Split => new RowButton("arrow.triangle.branch", Strings.T("callsActionSplit"), null),
        CallAction.HangUp => new RowButton("phone.down.fill", Strings.T(row.Phase == CallPhase.Active ? "stageControlEnd" : "stageControlCancel"), "Red"),
        _ => throw new InvalidOperationException("unknown call action " + action),
    };

    /// <summary>What a row's button does (Swift CallRowView.perform).</summary>
    private static void Perform(CallAction action, Row row, IActions actions)
    {
        switch (action)
        {
            case CallAction.Answer: actions.Answer(row.Id, row.Video); break;
            case CallAction.Decline: actions.Decline(row.Id); break;
            case CallAction.Hold: actions.Hold(row.Id); break;
            case CallAction.Resume: actions.Resume(row.Id); break;
            case CallAction.Split: actions.Split(row.Id); break;
            case CallAction.HangUp: actions.HangUp(row.Id); break;
        }
    }
}

/// <summary>
/// A small bordered button with a symbol and a label (CallRow.tsx SmallButton, SwiftUI .bordered .small): 18 high (20 regular), radius 5,
/// the tint at 0.2; in a flat capture the tinted fill is a material the capture draws grey, so it is the grey 0.245 white with the stage ink.
/// </summary>
internal sealed class RowButton : PressableScale
{
    private readonly string _symbol, _title;
    private readonly string? _tint;
    private readonly bool _regular;
    private readonly Border _face = new() { CornerRadius = new CornerRadius(5) };
    private readonly Icon _icon = new() { VerticalAlignment = VerticalAlignment.Center };
    private readonly AppText _text = new() { Weight = Tokens.Weight.Semibold, VerticalAlignment = VerticalAlignment.Center };
    private readonly List<IDisposable> _bindings = [];

    public RowButton(string symbol, string title, string? tint, bool regular = false)
    {
        _symbol = symbol;
        _title = title;
        _tint = tint;
        _regular = regular;
        HorizontalAlignment = HorizontalAlignment.Left;
        VerticalAlignment = VerticalAlignment.Center;
        AutomationProperties.SetName(this, title);
        _face.Height = regular ? 20 : 18;
        _face.Child = new StackPanel
        {
            Orientation = Orientation.Horizontal, Spacing = 9, VerticalAlignment = VerticalAlignment.Center,
            Margin = new Thickness(regular ? 8 : 7, 0), Children = { _icon, _text },
        };
        Content = _face;
        _text.Text = title;
        _text.Size = regular ? 12.5 : 11.5;
        _icon.Symbol = symbol;
        _icon.Size = symbol == "phone.down.fill" ? 14 : 11;
        Click += (_, _) => OnPress?.Invoke();
    }

    public Action? OnPress { get; set; }

    protected override void OnAttachedToVisualTree(VisualTreeAttachmentEventArgs e)
    {
        base.OnAttachedToVisualTree(e);
        Apply();
    }

    protected override void OnPropertyChanged(AvaloniaPropertyChangedEventArgs change)
    {
        base.OnPropertyChanged(change);
        if (change.Property == Surface.IsFlatProperty) Apply();
    }

    private void Apply()
    {
        foreach (var binding in _bindings) binding.Dispose();
        _bindings.Clear();
        var tint = Surface.GetIsFlat(this) ? null : _tint;
        if (tint is null)
        {
            _face.Background = new SolidColorBrush(Color.FromArgb(63, 255, 255, 255)); // rgba(255,255,255,0.245)
            _bindings.Add(ThemeTint.BindBrush(_text, TextBlock.ForegroundProperty, "StageText"));
            _bindings.Add(ThemeTint.BindBrush(_icon, Icon.ForegroundProperty, "StageText"));
        }
        else
        {
            _bindings.Add(ThemeTint.Bind(_face, Border.BackgroundProperty, tint, 0.2));
            _bindings.Add(ThemeTint.BindBrush(_text, TextBlock.ForegroundProperty, tint));
            _bindings.Add(ThemeTint.BindBrush(_icon, Icon.ForegroundProperty, tint));
        }
    }
}
