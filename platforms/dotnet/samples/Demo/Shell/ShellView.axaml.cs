using System.ComponentModel;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Demo.Core.Model;
using Demo.Core.View.Layout;
using Demo.Design;
using Demo.Editor;
using Demo.Inspector;
using Demo.Launch;
using Demo.Menu;
using Demo.Sidebar;
using Demo.Stage;
using Core = Demo.Core;
using Panel = Demo.Core.View.Layout.Panel;

namespace Demo.Shell;

/// <summary>
/// Shell.tsx: from 1000 wide the three panes (sidebar 272, stage flex with at least 440, inspector 288, 1 px hairlines), narrower the
/// <see cref="NarrowLayout"/>; the overlays (incoming call, account editor sheet, account menu host) on top. DataContext is the
/// <see cref="PhoneModelObserver"/>. Sets <see cref="Surface.IsFlat"/> from the launch and the <see cref="ShellState"/> properties.
/// </summary>
public partial class ShellView : UserControl
{
    private AppLaunch? _launch;
    private PhoneModelObserver? _observer;
    private bool? _narrow;
    private double _lastWidth;
    private Control? _sidebarPane, _inspectorPane;
    private DockPanel? _wide;
    private IncomingOverlayView? _incoming;
    private AccountEditorView? _editor;
    private AccountMenuHost? _menu;

    public ShellView()
    {
        InitializeComponent();
    }

    protected override void OnPropertyChanged(AvaloniaPropertyChangedEventArgs change)
    {
        base.OnPropertyChanged(change);
        if (change.Property == BoundsProperty) SyncLayout();
    }

    /// <summary>What the window was launched with: the flat-or-glass choice comes from it.</summary>
    public AppLaunch? Launch
    {
        get => _launch;
        set
        {
            _launch = value;
            Surface.SetIsFlat(this, value?.Flat ?? false);
            SafeArea.SetInsets(this, value is null ? Core.View.Layout.Insets.None : SafeArea.FromLaunch(value.Search));
        }
    }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (_observer is not null) _observer.PropertyChanged -= OnObserverChanged;
        _observer = DataContext as PhoneModelObserver;
        if (_observer is not null) _observer.PropertyChanged += OnObserverChanged;
        SyncLayout();
        SyncPanes();
        SyncOverlays();
    }

    private void OnObserverChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName != nameof(PhoneModelObserver.State)) return;
        SyncPanes();
        SyncOverlays();
    }

    private void SyncLayout()
    {
        var width = Bounds.Width;
        if (width <= 0) return;
        var narrow = !Breakpoint.IsWide(width);
        if (_narrow == narrow) return;
        var from = _lastWidth;
        _lastWidth = width;
        // The panel stays open only while the window stays on one side of the breakpoint (Breakpoint.PanelAfterResize).
        if (_narrow is not null) SetValue(ShellState.OpenPanelProperty, Breakpoint.PanelAfterResize(GetValue(ShellState.OpenPanelProperty), from, width));
        _narrow = narrow;
        SetValue(ShellState.IsNarrowProperty, narrow);
        Body.Children.Clear();
        _sidebarPane = _inspectorPane = null;
        _wide = null;
        if (narrow)
        {
            Body.Children.Add(new NarrowLayout());
        }
        else
        {
            _wide = BuildWide();
            Body.Children.Add(_wide);
            SyncPanes();
        }
    }

    private DockPanel BuildWide()
    {
        var wide = new DockPanel { LastChildFill = true };
        var stage = new Grid { MinWidth = Core.Design.Tokens.Layout.StageMinWidth, Children = { new StageView() } };
        AutomationProperties.SetAutomationId(stage, "pane-stage");
        wide.Children.Add(stage);
        return wide;
    }

    // Each side pane is mounted while the window flag says so, and built afresh when it comes back (the TS unmounts it).
    private void SyncPanes()
    {
        if (_wide is null) return;
        var show = _observer?.State.Window;
        Sync(ref _sidebarPane, show?.ShowSidebar ?? true, Dock.Left, Core.Design.Tokens.Layout.SidebarWidth, "pane-sidebar", "Brush.Panel", () => new SidebarView(), HorizontalAlignment.Right);
        Sync(ref _inspectorPane, show?.ShowInspector ?? true, Dock.Right, Core.Design.Tokens.Layout.InspectorWidth, "pane-inspector", "Brush.Panel", () => new InspectorView(), HorizontalAlignment.Left);
    }

    private void Sync(ref Control? pane, bool wanted, Dock dock, double width, string id, string background, Func<Control> view, HorizontalAlignment hairlineSide)
    {
        if (!wanted)
        {
            if (pane is not null) _wide!.Children.Remove(pane);
            pane = null;
            return;
        }
        if (pane is not null) return;
        var hairline = new Border { Width = Core.Design.Tokens.Layout.Hairline, HorizontalAlignment = hairlineSide, IsHitTestVisible = false };
        hairline.Bind(Border.BackgroundProperty, hairline.GetResourceObservable("Brush.Hairline"));
        var grid = new Grid { Width = width, Children = { view(), hairline } };
        grid.Bind(Avalonia.Controls.Panel.BackgroundProperty, grid.GetResourceObservable(background));
        AutomationProperties.SetAutomationId(grid, id);
        DockPanel.SetDock(grid, dock);
        _wide!.Children.Insert(0, grid);
        pane = grid;
    }

    // The overlays are mounted only while they apply, as Shell.tsx does; the account menu host is always there.
    private void SyncOverlays()
    {
        var state = _observer?.State;
        var ringing = state is not null && state.Call.Rows.Any(r => r.Phase == Core.CallPhase.Incoming);
        Toggle(ref _incoming, ringing, () => new IncomingOverlayView());
        Toggle(ref _editor, state?.AccountEditor is not null, () => new AccountEditorView());
        if (_menu is null)
        {
            _menu = new AccountMenuHost();
            Overlays.Children.Add(_menu);
        }
        else if (!Overlays.Children.Contains(_menu))
        {
            Overlays.Children.Add(_menu);
        }
    }

    private void Toggle<T>(ref T? slot, bool wanted, Func<T> create) where T : Control
    {
        if (wanted && slot is null)
        {
            slot = create();
            Overlays.Children.Insert(_menu is null ? Overlays.Children.Count : Overlays.Children.IndexOf(_menu), slot);
        }
        else if (!wanted && slot is not null)
        {
            Overlays.Children.Remove(slot);
            slot = null;
        }
    }
}
