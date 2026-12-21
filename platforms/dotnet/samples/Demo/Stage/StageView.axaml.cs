using System.ComponentModel;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Data;
using Avalonia.Layout;
using Demo.Core;
using Demo.Core.Model;
using Demo.Core.View;
using Demo.Core.View.Stage;
using Demo.Design;
using Demo.Shell;
using CallState = Demo.Core.Kit.CallState;

namespace Demo.Stage;

/// <summary>
/// Stage.tsx: the middle of the window. Backdrop, the far end's black (the web has no picture), the dim over a held video call, the
/// centre (hero), the local preview, the tiles or the call list, and on top the controls layer (top bar, toast, control bar). Every
/// later view is composed here, mounted only while it applies as the TS does. Safe-area insets are the narrow slice's: none here.
/// </summary>
public partial class StageView : UserControl
{
    private const double SidePadding = 24, ControlsInset = 14;

    private StageCentreView? _centre;
    private Control? _preview, _tiles, _list, _bar;
    private double _listBottom;
    private Control? _measuredList;
    private bool _narrow;
    private PhoneModelObserver? _observer;

    public StageView()
    {
        InitializeComponent();
        StageFollow.State(this, o =>
        {
            _observer = o;
            Refresh();
        });
    }

    // The call list's bottom, for the phone layout where the centre starts under it (Stage.tsx listBottom: the list's own layout).
    private void MeasureList(Control? list)
    {
        if (_measuredList is not null) _measuredList.PropertyChanged -= OnListChanged;
        _measuredList = list;
        if (list is not null) list.PropertyChanged += OnListChanged;
    }

    private void OnListChanged(object? sender, AvaloniaPropertyChangedEventArgs e)
    {
        if (e.Property != BoundsProperty || sender is not Control list) return;
        var bottom = ListLayer.Margin.Top + list.Bounds.Bottom;
        if (Math.Abs(bottom - _listBottom) < 0.5) return;
        _listBottom = bottom;
        Refresh();
    }

    protected override void OnPropertyChanged(AvaloniaPropertyChangedEventArgs change)
    {
        base.OnPropertyChanged(change);
        if (change.Property == ShellState.IsNarrowProperty || change.Property == SafeArea.InsetsProperty || change.Property == BoundsProperty) Refresh();
    }

    private void Refresh()
    {
        if (_observer is null) return;
        _narrow = ShellState.GetIsNarrow(this);
        var insets = SafeArea.GetInsets(this);
        var state = _observer.State;
        var call = state.Call;
        var status = call.Status;
        var isActive = ViewStates.IsCallActive(call);
        var idle = ViewStates.IsCallIdle(call);
        var active = status as CallState.Active;
        var activeVideo = active?.Video == true;
        var showsTiles = call.Tiles.Count >= 2;
        var showsVideo = activeVideo && call.HasRemotePicture && !showsTiles;
        var dimmed = showsVideo && active is { Held: true } or { RemoteHeld: true };
        var ringing = call.Rows.Any(r => r.Phase == CallPhase.Incoming);
        var showList = StageLayout.ShowsCallList(_narrow, call.Rows.Count);

        Video.Opacity = showsVideo ? 1 : 0;
        Dim.IsVisible = dimmed;

        // On a phone the call list sits over the stage: the centre starts under it and the hero shrinks to fit.
        var topPad = _narrow && showList ? _listBottom + 8 : insets.Top;
        var bottomPad = (idle ? 0 : 90) + insets.Bottom;
        CentreLayer.Margin = new Thickness(SidePadding + insets.Left, topPad, SidePadding + insets.Right, bottomPad);
        _centre = Mount(CentreLayer, !showsTiles, _centre, () => new StageCentreView { HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center });
        if (_centre is not null) _centre.Hero = _narrow ? StageLayout.HeroSizeFor(Bounds.Height - topPad - bottomPad) : HeroSize.Full;

        // The local preview: bottom right, over the control bar (14 + 104).
        PreviewLayer.Margin = Edges(insets, ControlsInset, bottom: ControlsInset + 104 + insets.Bottom);
        TilesLayer.Margin = Edges(insets, ControlsInset);
        ListLayer.Margin = Edges(insets, ControlsInset, top: ControlsInset + 52 + insets.Top);
        Controls.Margin = Edges(insets, ControlsInset);
        _preview = Mount(PreviewLayer, isActive && !showsTiles && activeVideo, _preview, () => new LocalPreviewView { HorizontalAlignment = HorizontalAlignment.Right, VerticalAlignment = VerticalAlignment.Bottom });

        if (showsTiles)
        {
            _list = Mount(ListLayer, false, _list, () => throw new InvalidOperationException());
            ListLayer.IsVisible = false;
            MeasureList(null);
            if (_tiles is null)
            {
                var head = new Panel { Margin = new Thickness(0, 52, 0, 0) };
                head.Children.Add(new CallListView());
                var tiles = new CallTilesView { Margin = new Thickness(0, 12, 0, 12) };
                Grid.SetRow(tiles, 1);
                TilesLayer.Children.Add(head);
                TilesLayer.Children.Add(tiles);
                _tiles = head;
            }
        }
        else
        {
            if (_tiles is not null) TilesLayer.Children.Clear();
            _tiles = null;
            ListLayer.IsVisible = showList;
            ListLayer.HorizontalAlignment = HorizontalAlignment.Stretch;
            _list = Mount(ListLayer, showList, _list, () => new CallListView { HorizontalAlignment = _narrow ? HorizontalAlignment.Stretch : HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Top });
            MeasureList(_list);
        }

        // The control bar of a call that is not ringing; the Grid rows are top bar, toast, the rest, bar.
        var wantBar = !idle && !ringing;
        if (wantBar && _bar is null)
        {
            _bar = new ControlBarView { Margin = new Thickness(0, 10, 0, 0) };
            Grid.SetRow(_bar, 3);
            Controls.Children.Add(_bar);
        }
        else if (!wantBar && _bar is not null)
        {
            Controls.Children.Remove(_bar);
            _bar = null;
        }
    }

    /// <summary>Stage.tsx edges(): the base on every side plus the safe area (a side can be given in full).</summary>
    private static Thickness Edges(Core.View.Layout.Insets insets, double basis, double? top = null, double? bottom = null) =>
        new(basis + insets.Left, top ?? basis + insets.Top, basis + insets.Right, bottom ?? basis + insets.Bottom);

    private static T? Mount<T>(Panel host, bool wanted, T? current, Func<T> make) where T : Control
    {
        if (wanted && current is null)
        {
            current = make();
            host.Children.Add(current);
        }
        else if (!wanted && current is not null)
        {
            host.Children.Remove(current);
            current = null;
        }
        return current;
    }
}

/// <summary>Views that follow the observer's State: subscribed while attached, re-read on every new State.</summary>
internal static class StageFollow
{
    public static void State(Control owner, Action<PhoneModelObserver> refresh)
    {
        PhoneModelObserver? observer = null;

        void OnChanged(object? sender, PropertyChangedEventArgs e)
        {
            if (e.PropertyName == nameof(PhoneModelObserver.State) && observer is not null) refresh(observer);
        }

        void Unbind()
        {
            if (observer is not null) observer.PropertyChanged -= OnChanged;
            observer = null;
        }

        void Bind()
        {
            Unbind();
            observer = owner.DataContext as PhoneModelObserver;
            if (observer is null) return;
            observer.PropertyChanged += OnChanged;
            refresh(observer);
        }

        owner.DataContextChanged += (_, _) => Bind();
        owner.AttachedToVisualTree += (_, _) => Bind();
        owner.DetachedFromVisualTree += (_, _) => Unbind();
        Bind();
    }

    /// <summary>Text of a key of the strings, following the language live.</summary>
    public static void Text(Control target, AvaloniaProperty property, string key) =>
        target.Bind(property, new Binding($"[{key}]") { Source = Loc.Instance, Mode = BindingMode.OneWay });
}
