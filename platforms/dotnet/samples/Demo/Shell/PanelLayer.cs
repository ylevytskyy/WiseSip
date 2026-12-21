using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Threading;
using Demo.Core.View.Layout;
using Demo.Inspector;
using Demo.Sidebar;
using Core = Demo.Core;
using LayoutPanel = Demo.Core.View.Layout.Panel;

namespace Demo.Shell;

/// <summary>
/// NarrowShell.tsx PanelLayer: the open panel over the stage with a dimmed scrim. The sidebar comes from the left (272), the
/// inspector from the right (288); up to 440 pt a panel is the whole window. Scrim and panel start under the two top buttons, so
/// those stay in reach: the other one swaps the panel, the same one closes it. A click on the scrim and Escape close it. A panel's
/// view is mounted only while it is open (the TS unmounts it) and slides in over <see cref="ShellState.SlideMsProperty"/> ms.
/// </summary>
public sealed class PanelLayer : Avalonia.Controls.Panel
{
    private const double ScrimOpacity = 0.4;

    private LayoutPanel? _shown;
    private Control? _scrim, _slide;
    private TranslateTransform? _move;
    private DispatcherTimer? _timer;
    private TopLevel? _top;

    protected override void OnPropertyChanged(AvaloniaPropertyChangedEventArgs change)
    {
        base.OnPropertyChanged(change);
        if (change.Property == ShellState.OpenPanelProperty || change.Property == SafeArea.InsetsProperty || change.Property == BoundsProperty) Sync();
    }

    protected override void OnAttachedToVisualTree(VisualTreeAttachmentEventArgs e)
    {
        base.OnAttachedToVisualTree(e);
        _top = TopLevel.GetTopLevel(this);
        _top?.AddHandler(KeyDownEvent, OnKeyDown, Avalonia.Interactivity.RoutingStrategies.Tunnel);
        Sync();
    }

    protected override void OnDetachedFromVisualTree(VisualTreeAttachmentEventArgs e)
    {
        base.OnDetachedFromVisualTree(e);
        _top?.RemoveHandler(KeyDownEvent, OnKeyDown);
        _top = null;
        _timer?.Stop();
    }

    private void OnKeyDown(object? sender, KeyEventArgs e)
    {
        if (e.Key == Key.Escape && ShellState.GetOpenPanel(this) is not null) ShellState.Close(this);
    }

    private void Sync()
    {
        var open = ShellState.GetOpenPanel(this);
        var insets = SafeArea.GetInsets(this);
        if (open != _shown)
        {
            _shown = open;
            _timer?.Stop();
            Children.Clear();
            _scrim = _slide = null;
            if (open is { } panel) Mount(panel, insets);
        }
        else if (open is { } same)
        {
            Place(same, insets);
        }
    }

    private void Mount(LayoutPanel panel, Core.View.Layout.Insets insets)
    {
        _scrim = new Border { Background = new SolidColorBrush(Colors.Black, ScrimOpacity) };
        AutomationProperties.SetAutomationId(_scrim, "panel-scrim");
        AutomationProperties.SetName(_scrim, "Close panel");
        _scrim.PointerPressed += (_, e) =>
        {
            e.Handled = true;
            ShellState.Close(this);
        };

        var left = panel == LayoutPanel.Sidebar;
        Control view = left ? new SidebarView() : new InspectorView();
        var hairline = new Border { Width = Core.Design.Tokens.Layout.Hairline, HorizontalAlignment = left ? HorizontalAlignment.Right : HorizontalAlignment.Left, IsHitTestVisible = false };
        hairline.Bind(Border.BackgroundProperty, hairline.GetResourceObservable("Brush.Hairline"));
        var inner = new Border { Child = view };
        var body = new Grid { Children = { inner, hairline } };
        var slide = new Border { Child = body, HorizontalAlignment = left ? HorizontalAlignment.Left : HorizontalAlignment.Right, VerticalAlignment = VerticalAlignment.Stretch };
        slide.Bind(Border.BackgroundProperty, slide.GetResourceObservable("Brush.Panel"));
        AutomationProperties.SetAutomationId(slide, left ? "panel-sidebar" : "panel-inspector");
        _move = new TranslateTransform();
        slide.RenderTransform = _move;
        _slide = slide;
        Children.Add(_scrim);
        Children.Add(slide);
        Place(panel, insets);
        SlideIn(panel);
    }

    // The panel's box: under the top buttons, the window's width up to 440, the safe area's side and bottom kept clear inside it.
    private void Place(LayoutPanel panel, Core.View.Layout.Insets insets)
    {
        if (_scrim is null || _slide is not Border slide) return;
        var left = panel == LayoutPanel.Sidebar;
        var top = Insets.PanelTop(insets);
        var side = left ? insets.Left : insets.Right;
        _scrim.Margin = new Thickness(0, top, 0, 0);
        slide.Margin = new Thickness(0, top, 0, 0);
        slide.Width = Breakpoint.PanelWidth(Bounds.Width, left ? Core.Design.Tokens.Layout.SidebarWidth : Core.Design.Tokens.Layout.InspectorWidth) + side;
        slide.Padding = new Thickness(0, 0, 0, insets.Bottom);
        var body = (Grid)slide.Child!;
        ((Border)body.Children[0]).Padding = left ? new Thickness(side, 0, 0, 0) : new Thickness(0, 0, side, 0);
    }

    private void SlideIn(LayoutPanel panel)
    {
        var from = ShellState.GetSlideMs(this);
        if (_move is null || _slide is null) return;
        var start = (panel == LayoutPanel.Sidebar ? -1 : 1) * (_slide.Width > 0 ? _slide.Width : 272);
        if (from <= 0)
        {
            _move.X = 0;
            return;
        }
        _move.X = start;
        var begun = DateTime.UtcNow;
        _timer?.Stop();
        _timer = new DispatcherTimer(TimeSpan.FromMilliseconds(16), DispatcherPriority.Render, (_, _) =>
        {
            var t = Math.Min(1, (DateTime.UtcNow - begun).TotalMilliseconds / from);
            // Animated.timing's default ease in out.
            var eased = t < 0.5 ? 2 * t * t : 1 - Math.Pow(-2 * t + 2, 2) / 2;
            _move.X = start * (1 - eased);
            if (t >= 1) _timer?.Stop();
        });
        _timer.Start();
    }
}
