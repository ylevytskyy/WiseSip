using System.Globalization;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Documents;
using Avalonia.Media;
using Demo.Core.Design;

namespace Demo.Design;

/// <summary>
/// An icon of design/icons.tsx: the glyph of the SF Symbol <see cref="Symbol"/> in the Material Design Icons font, in a Size by Size
/// box with the glyph centred (the font's ascent plus descent is exactly its em). The colour is Foreground, else the inherited
/// text foreground, else the primary tone.
/// </summary>
public class Icon : Control
{
    // The collection key plus family name as one STRING: new FontFamily(new Uri(key), name) silently falls back to the system font.
    private static readonly Typeface IconTypeface = new(new FontFamily(IconTable.FontUri));

    public static readonly StyledProperty<string?> SymbolProperty = AvaloniaProperty.Register<Icon, string?>(nameof(Symbol));
    public static readonly StyledProperty<double> SizeProperty = AvaloniaProperty.Register<Icon, double>(nameof(Size), 14);
    public static readonly StyledProperty<IBrush?> ForegroundProperty = TextElement.ForegroundProperty.AddOwner<Icon>();

    static Icon()
    {
        AffectsMeasure<Icon>(SizeProperty);
        AffectsRender<Icon>(SymbolProperty, SizeProperty, ForegroundProperty);
    }

    /// <summary>
    /// The SF Symbol name (Core IconTable); XAML: &lt;Icon Symbol="phone.fill" Size="14" /&gt;. Not called Name: the XAML name generator
    /// reads every Name attribute as a field name (NOT-1:1 with the brief's Name=).
    /// </summary>
    public string? Symbol { get => GetValue(SymbolProperty); set => SetValue(SymbolProperty, value); }


    public double Size { get => GetValue(SizeProperty); set => SetValue(SizeProperty, value); }

    public IBrush? Foreground { get => GetValue(ForegroundProperty); set => SetValue(ForegroundProperty, value); }

    protected override Size MeasureOverride(Size availableSize) => new(Size, Size);

    public override void Render(DrawingContext context)
    {
        if (string.IsNullOrEmpty(Symbol)) return;
        var brush = Foreground ?? (this.TryFindResource("Brush.Primary", ActualThemeVariant, out var primary) ? primary as IBrush : null) ?? Brushes.Black;
        var text = new FormattedText(IconTable.Glyph(Symbol), CultureInfo.InvariantCulture, FlowDirection.LeftToRight, IconTypeface, Size, brush);
        context.DrawText(text, new Point((Size - text.Width) / 2, (Size - text.Height) / 2));
    }
}
