using Avalonia;
using Avalonia.Controls;
using Avalonia.Media;

namespace Demo.Design.Controls;

/// <summary>
/// The translucent fill and a hairline outline that takes no room (view/stage/surface.tsx StageGlass). When the surface is flat
/// (Surface.IsFlat, capture=flat) nothing is drawn but the radius.
/// </summary>
public class StageGlass : Decorator
{
    public static readonly StyledProperty<double> RadiusProperty = AvaloniaProperty.Register<StageGlass, double>(nameof(Radius));
    public static readonly StyledProperty<Control?> ContentProperty = AvaloniaProperty.Register<StageGlass, Control?>(nameof(Content));

    private readonly Border _fill = new();
    private readonly Border _outline = new() { BorderThickness = new Thickness(1), IsHitTestVisible = false };
    private readonly Panel _slot = new();
    private IDisposable? _fillBinding;

    public StageGlass()
    {
        _outline.Bind(Border.BorderBrushProperty, _outline.GetResourceObservable("Brush.Hairline"));
        _fill.Child = _slot;
        Child = new Grid { Children = { _fill, _outline } };
        Apply();
    }

    public double Radius { get => GetValue(RadiusProperty); set => SetValue(RadiusProperty, value); }

    [Avalonia.Metadata.Content]
    public Control? Content { get => GetValue(ContentProperty); set => SetValue(ContentProperty, value); }

    protected override void OnPropertyChanged(AvaloniaPropertyChangedEventArgs change)
    {
        base.OnPropertyChanged(change);
        if (change.Property == RadiusProperty) Apply();
        else if (change.Property == Surface.IsFlatProperty) Apply();
        else if (change.Property == ContentProperty)
        {
            _slot.Children.Clear();
            if (Content is { } content) _slot.Children.Add(content);
        }
    }

    private void Apply()
    {
        var flat = Surface.GetIsFlat(this);
        _fill.CornerRadius = new CornerRadius(Radius);
        _outline.CornerRadius = new CornerRadius(Radius);
        _outline.IsVisible = !flat;
        _fillBinding?.Dispose();
        _fillBinding = null;
        if (flat) _fill.ClearValue(Border.BackgroundProperty);
        else _fillBinding = _fill.Bind(Border.BackgroundProperty, _fill.GetResourceObservable("Brush.Glass"));
    }
}

/// <summary>
/// A translucent panel with a hairline border that takes room (design/components.tsx Glass; the web blur is not drawn). The border
/// is its own layer over the fill, as CSS paints it.
/// </summary>
public class Glass : Decorator
{
    public static readonly StyledProperty<double> RadiusProperty = AvaloniaProperty.Register<Glass, double>(nameof(Radius), 12);
    public static readonly StyledProperty<Control?> ContentProperty = AvaloniaProperty.Register<Glass, Control?>(nameof(Content));

    private readonly Border _fill = new();
    private readonly Border _outline = new() { BorderThickness = new Thickness(1), IsHitTestVisible = false };
    private readonly Panel _slot = new() { Margin = new Thickness(1) };

    public Glass()
    {
        _fill.Bind(Border.BackgroundProperty, _fill.GetResourceObservable("Brush.Glass"));
        _outline.Bind(Border.BorderBrushProperty, _outline.GetResourceObservable("Brush.Hairline"));
        Child = new Grid { Children = { _fill, _slot, _outline } };
        Apply();
    }

    public double Radius { get => GetValue(RadiusProperty); set => SetValue(RadiusProperty, value); }

    [Avalonia.Metadata.Content]
    public Control? Content { get => GetValue(ContentProperty); set => SetValue(ContentProperty, value); }

    protected override void OnPropertyChanged(AvaloniaPropertyChangedEventArgs change)
    {
        base.OnPropertyChanged(change);
        if (change.Property == RadiusProperty) Apply();
        else if (change.Property == ContentProperty)
        {
            _slot.Children.Clear();
            if (Content is { } content) _slot.Children.Add(content);
        }
    }

    private void Apply()
    {
        _fill.CornerRadius = new CornerRadius(Radius);
        _outline.CornerRadius = new CornerRadius(Radius);
    }
}
