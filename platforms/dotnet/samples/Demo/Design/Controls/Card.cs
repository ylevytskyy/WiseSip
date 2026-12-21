using Avalonia;
using Avalonia.Controls;
using Avalonia.Data;
using Avalonia.Media;

namespace Demo.Design;

/// <summary>
/// Swift DSCardModifier (components.tsx Card): the card fill with a 1 px hairline stroke, radius 12 unless given. Like the TS View
/// the border sits inside the size and the padding inside the border.
/// </summary>
public class Card : Border
{
    public static readonly StyledProperty<double> RadiusProperty = AvaloniaProperty.Register<Card, double>(nameof(Radius), 12);

    static Card() => RadiusProperty.Changed.AddClassHandler<Card>((card, _) => card.CornerRadius = new CornerRadius(card.Radius));

    public Card()
    {
        BorderThickness = new Thickness(1);
        CornerRadius = new CornerRadius(Radius);
        // Template priority: a Background set on the card (a literal of the TSX) wins over the palette.
        this.Bind(BackgroundProperty, this.GetResourceObservable("Brush.Card"), BindingPriority.Template);
        this.Bind(BorderBrushProperty, this.GetResourceObservable("Brush.Hairline"), BindingPriority.Template);
    }

    /// <summary>The corner radius (Tokens.Radius.*); the TS prop radius.</summary>
    public double Radius { get => GetValue(RadiusProperty); set => SetValue(RadiusProperty, value); }
}

/// <summary>Palette colours with an opacity (palette.ts withOpacity), followed live with the theme.</summary>
internal static class ThemeTint
{
    /// <summary>The colour at another opacity: alpha times opacity to three decimals, as palette.ts withOpacity.</summary>
    public static Color WithOpacity(Color color, double opacity)
    {
        var alpha = Math.Floor(color.A / 255.0 * opacity * 1000 + 0.5) / 1000;
        return Color.FromArgb((byte)Math.Round(alpha * 255, MidpointRounding.AwayFromZero), color.R, color.G, color.B);
    }

    /// <summary>Binds a brush property to the palette colour <c>Color.&lt;name&gt;</c> at an opacity.</summary>
    public static IDisposable Bind(StyledElement target, AvaloniaProperty property, string name, double opacity = 1, BindingPriority priority = BindingPriority.LocalValue) =>
        target.Bind(property, new Mapped(target.GetResourceObservable("Color." + name), v => v is Color c ? new SolidColorBrush(WithOpacity(c, opacity)) : null), priority);

    /// <summary>Binds a property to <c>Brush.&lt;name&gt;</c>.</summary>
    public static IDisposable BindBrush(StyledElement target, AvaloniaProperty property, string name, BindingPriority priority = BindingPriority.LocalValue) =>
        target.Bind(property, target.GetResourceObservable("Brush." + name), priority);

    private sealed class Mapped(IObservable<object?> source, Func<object?, object?> map) : IObservable<object?>
    {
        public IDisposable Subscribe(IObserver<object?> observer) => source.Subscribe(new Forward(observer, map));

        private sealed class Forward(IObserver<object?> next, Func<object?, object?> map) : IObserver<object?>
        {
            public void OnNext(object? value) => next.OnNext(map(value));

            public void OnError(Exception error) => next.OnError(error);

            public void OnCompleted() => next.OnCompleted();
        }
    }
}
