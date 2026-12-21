using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Demo.Core.Design;

namespace Demo.Design.Controls;

/// <summary>
/// The neutral (or destructive) action button, 34 high (design/components.tsx SecondaryButton): the control fill, or the red at 12 %
/// with a red 28 % border when destructive; a hairline border otherwise.
/// </summary>
public class SecondaryButton : PressableButton
{
    public static readonly StyledProperty<string?> TitleProperty = AvaloniaProperty.Register<SecondaryButton, string?>(nameof(Title));
    public static readonly StyledProperty<string?> SymbolProperty = AvaloniaProperty.Register<SecondaryButton, string?>(nameof(Symbol));
    public static readonly StyledProperty<bool> DestructiveProperty = AvaloniaProperty.Register<SecondaryButton, bool>(nameof(Destructive));

    private readonly Border _face;
    private readonly Border _outline = new() { CornerRadius = new CornerRadius(8), BorderThickness = new Thickness(1), IsHitTestVisible = false };
    private readonly Icon _icon = new() { Size = 12, IsVisible = false };
    private readonly AppText _text = new() { Size = 13, Weight = Tokens.Weight.Medium };

    public SecondaryButton()
    {
        _face = new Border
        {
            Height = 34,
            CornerRadius = new CornerRadius(8),
            Child = new Grid
            {
                Children =
                {
                    // 1 border + 12 padding; the border is its own layer over the fill, as CSS paints it (Avalonia's own border stops the fill half way in).
                    new StackPanel
                    {
                        Orientation = Orientation.Horizontal, Spacing = 6, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center,
                        Margin = new Thickness(13, 0), Children = { _icon, _text },
                    },
                    _outline,
                },
            },
        };
        Content = _face;
        ActualThemeVariantChanged += (_, _) => Colour();
        Colour();
    }

    public string? Title { get => GetValue(TitleProperty); set => SetValue(TitleProperty, value); }

    public string? Symbol { get => GetValue(SymbolProperty); set => SetValue(SymbolProperty, value); }

    public bool Destructive { get => GetValue(DestructiveProperty); set => SetValue(DestructiveProperty, value); }

    protected override void OnPropertyChanged(AvaloniaPropertyChangedEventArgs change)
    {
        base.OnPropertyChanged(change);
        if (change.Property == TitleProperty)
        {
            _text.Text = Title;
            AutomationProperties.SetName(this, Title);
        }
        else if (change.Property == SymbolProperty)
        {
            _icon.Symbol = Symbol;
            _icon.IsVisible = !string.IsNullOrEmpty(Symbol);
        }
        else if (change.Property == DestructiveProperty) Colour();
    }

    protected override void OnAttachedToVisualTree(VisualTreeAttachmentEventArgs e)
    {
        base.OnAttachedToVisualTree(e);
        Colour();
    }

    // Palette brushes are looked up for the current theme variant; the red at an opacity is derived from its colour (palette.ts withOpacity).
    private void Colour()
    {
        IBrush? Brush(string key) => this.TryFindResource(key, ActualThemeVariant, out var value) ? value as IBrush : null;
        IBrush? Red(double opacity) =>
            this.TryFindResource("Color.Red", ActualThemeVariant, out var value) && value is Color c
                ? new SolidColorBrush(Color.FromArgb((byte)Math.Round(Math.Floor(c.A / 255.0 * opacity * 1000 + 0.5) / 1000 * 255, MidpointRounding.AwayFromZero), c.R, c.G, c.B))
                : null;
        var tint = Brush(Destructive ? "Brush.Red" : "Brush.Primary");
        _face.Background = Destructive ? Red(0.12) : Brush("Brush.ControlFill");
        _outline.BorderBrush = Destructive ? Red(0.28) : Brush("Brush.Hairline");
        _icon.Foreground = tint;
        _text.Foreground = tint;
    }
}
