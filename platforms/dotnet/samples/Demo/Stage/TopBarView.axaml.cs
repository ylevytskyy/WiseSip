using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using Demo.Core;
using Demo.Core.Design;
using Demo.Core.Kit;
using Demo.Core.Model;
using Demo.Core.View;
using Demo.Core.View.Layout;
using Demo.Core.View.Stage;
using Demo.Design;
using Demo.Design.Controls;
using Demo.Shell;
using Panel = Demo.Core.View.Layout.Panel;

namespace Demo.Stage;

/// <summary>
/// TopBar.tsx: the sidebar and inspector toggles at the corners and, over a running call, the call header between them. In the
/// three-pane window a toggle acts on the window flags; narrow, on the shell's open panel (Shell.tsx narrowActions). With the
/// sidebar hidden the left toggle leaves 68 for the traffic lights (not on a phone).
/// </summary>
public partial class TopBarView : UserControl
{
    private PhoneModelObserver? _observer;
    private bool? _dialerOn, _inspectorOn;
    private IDisposable? _dialerInk, _inspectorInk;
    private CallHeader? _header;

    public TopBarView()
    {
        InitializeComponent();
        DialerToggle.Click += (_, _) => Toggle(Panel.Sidebar);
        InspectorToggle.Click += (_, _) => Toggle(Panel.Inspector);
        StageFollow.State(this, o =>
        {
            _observer = o;
            Refresh();
        });
    }

    protected override void OnPropertyChanged(AvaloniaPropertyChangedEventArgs change)
    {
        base.OnPropertyChanged(change);
        if (change.Property == ShellState.IsNarrowProperty || change.Property == ShellState.OpenPanelProperty) Refresh();
    }

    private void Toggle(Panel panel)
    {
        if (ShellState.GetIsNarrow(this))
        {
            ShellState.Toggle(this, panel);
            return;
        }
        if (_observer is null) return;
        if (panel == Panel.Sidebar) _observer.Actions.ToggleSidebar();
        else _observer.Actions.ToggleInspector();
    }

    private void Refresh()
    {
        if (_observer is null) return;
        var narrow = ShellState.GetIsNarrow(this);
        var open = ShellState.GetOpenPanel(this);
        var state = _observer.State;
        var sidebarOn = narrow ? open == Panel.Sidebar : state.Window.ShowSidebar;
        var inspectorOn = narrow ? open == Panel.Inspector : state.Window.ShowInspector;
        DialerSlot.Margin = new Thickness(sidebarOn || narrow ? 0 : 68, 0, 0, 0);
        // The 32 by 28 button is under 44 pt: on a phone the tap counts in the room around it (the drawing stays).
        var slop = narrow ? new Thickness(6, 8) : default;
        var outside = narrow ? new Thickness(-6, -8) : default;
        foreach (var toggle in new[] { DialerToggle, InspectorToggle })
        {
            toggle.Padding = slop;
            toggle.Margin = outside;
        }
        if (_dialerOn != sidebarOn)
        {
            _dialerOn = sidebarOn;
            _dialerInk?.Dispose();
            _dialerInk = ThemeTint.BindBrush(DialerIcon, Icon.ForegroundProperty, sidebarOn ? "StageText" : "Secondary");
        }
        if (_inspectorOn != inspectorOn)
        {
            _inspectorOn = inspectorOn;
            _inspectorInk?.Dispose();
            _inspectorInk = ThemeTint.BindBrush(InspectorIcon, Icon.ForegroundProperty, inspectorOn ? "StageText" : "Secondary");
        }

        var showHeader = ViewStates.IsCallActive(state.Call) && state.Call.Tiles.Count < 2;
        if (showHeader)
        {
            _header ??= new CallHeader();
            if (_header.Parent is null) HeaderSlot.Children.Add(_header);
            _header.Show(state.Call, narrow);
        }
        else if (_header is not null)
        {
            HeaderSlot.Children.Clear();
            _header = null;
        }
    }

    /// <summary>Over a running call: who, how long, and what the call carries (Swift CallHeader).</summary>
    private sealed class CallHeader : StageGlass
    {
        private readonly StackPanel _row = new() { Orientation = Orientation.Horizontal, Spacing = 9, VerticalAlignment = VerticalAlignment.Center };

        public CallHeader()
        {
            Radius = 999;
            HorizontalAlignment = HorizontalAlignment.Left;
            AutomationProperties.SetAutomationId(this, "call-header");
            Content = new Border { Padding = new Thickness(5, 5, 10, 5), Child = _row };
        }

        public void Show(CallView call, bool narrow)
        {
            var peer = new Peer(call.Peer ?? "?");
            var video = call.Status is CallState.Active { Video: true };
            _row.Children.Clear();
            _row.Children.Add(new Avatar { Peer = call.Peer ?? "?", Size = 24, VerticalAlignment = VerticalAlignment.Center });
            _row.Children.Add(new AppText { Text = peer.Name, Size = 13, Weight = Tokens.Weight.Semibold, Tone = AppTextTone.Stage, Lines = 1, MaxWidth = 160, VerticalAlignment = VerticalAlignment.Center });
            if (call.ElapsedSeconds is { } seconds)
            {
                var clock = new AppText { Text = StageClock.FormatClock(seconds), Size = 13, Weight = Tokens.Weight.Medium, Digits = true, Tone = AppTextTone.StageSecondary, VerticalAlignment = VerticalAlignment.Center };
                AutomationProperties.SetAutomationId(clock, "call-clock");
                _row.Children.Add(clock);
            }
            if (call.Muted)
            {
                var muted = new Icon { Symbol = "mic.slash.fill", Size = 11, VerticalAlignment = VerticalAlignment.Center };
                ThemeTint.BindBrush(muted, Icon.ForegroundProperty, "Red");
                _row.Children.Add(muted);
            }
            // The chips go first when the bar is short: the capsule clips them from the right and never reaches the toggles.
            var chips = new StackPanel { Orientation = Orientation.Horizontal, Spacing = Tokens.Spacing.Xs, ClipToBounds = true, VerticalAlignment = VerticalAlignment.Center };
            // On a phone the resolution chip costs the name and the clock: only the audio codec stays.
            if (video && !narrow) chips.Children.Add(new Chip { Text = "H.264 · 640×480", Tint = "Cyan" });
            chips.Children.Add(new Chip { Text = "G.711", Tint = "Violet" });
            _row.Children.Add(chips);
        }
    }
}
