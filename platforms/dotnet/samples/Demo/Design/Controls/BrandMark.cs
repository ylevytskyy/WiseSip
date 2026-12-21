using Avalonia;
using Avalonia.Controls;
using Avalonia.Data;
using Avalonia.Layout;
using Avalonia.Media;

namespace Demo.Design;

/// <summary>
/// The app's mark: a handset in a rounded square of the brand gradient with the violet glow below it (components.tsx BrandMark:
/// radius size*0.28, shadow 0 size*0.1 size*0.3 violet at 0.45, glyph size*0.5).
/// </summary>
public class BrandMark : Border
{
    public static readonly StyledProperty<double> SizeProperty = AvaloniaProperty.Register<BrandMark, double>(nameof(Size), 28);
    public static readonly StyledProperty<Color> GlowProperty = AvaloniaProperty.Register<BrandMark, Color>(nameof(Glow));

    private readonly Icon _icon = new() { Symbol = "phone.connection.fill", Foreground = Brushes.White, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center };

    static BrandMark()
    {
        SizeProperty.Changed.AddClassHandler<BrandMark>((m, _) => m.Apply());
        GlowProperty.Changed.AddClassHandler<BrandMark>((m, _) => m.Apply());
    }

    public BrandMark()
    {
        Child = _icon;
        HorizontalAlignment = HorizontalAlignment.Left;
        VerticalAlignment = VerticalAlignment.Top;
        this.Bind(BackgroundProperty, this.GetResourceObservable("Brush.Brand"), BindingPriority.Template);
        this.Bind(GlowProperty, this.GetResourceObservable("Color.Violet"));
        Apply();
    }

    public double Size { get => GetValue(SizeProperty); set => SetValue(SizeProperty, value); }

    /// <summary>The violet of the palette, followed live.</summary>
    public Color Glow { get => GetValue(GlowProperty); private set => SetValue(GlowProperty, value); }

    private void Apply()
    {
        Width = Size;
        Height = Size;
        CornerRadius = new CornerRadius(Size * 0.28);
        _icon.Size = Size * 0.5;
        BoxShadow = new BoxShadows(new BoxShadow { OffsetX = 0, OffsetY = Size * 0.1, Blur = Size * 0.3, Color = ThemeTint.WithOpacity(Glow, 0.45) });
    }
}
