using Avalonia;
using Avalonia.Controls;
using Avalonia.Layout;
using Demo.Core.Design;

namespace Demo.Design;

/// <summary>A small label in a capsule: a codec, a transport, a state (components.tsx Chip).</summary>
public class Chip : Border
{
    public static readonly StyledProperty<string?> TextProperty = AvaloniaProperty.Register<Chip, string?>(nameof(Text));
    public static readonly StyledProperty<string?> SymbolProperty = AvaloniaProperty.Register<Chip, string?>(nameof(Symbol));
    public static readonly StyledProperty<string?> TintProperty = AvaloniaProperty.Register<Chip, string?>(nameof(Tint));

    private readonly AppText _text = new() { Size = 10.5, Weight = Tokens.Weight.Semibold, Lines = 1, VerticalAlignment = VerticalAlignment.Center };
    private readonly Icon _icon = new() { Size = 9, VerticalAlignment = VerticalAlignment.Center, IsVisible = false };
    private IDisposable? _tintBinding;

    static Chip()
    {
        TextProperty.Changed.AddClassHandler<Chip>((c, _) => c._text.Text = c.Text);
        SymbolProperty.Changed.AddClassHandler<Chip>((c, _) =>
        {
            c._icon.Symbol = c.Symbol;
            c._icon.IsVisible = !string.IsNullOrEmpty(c.Symbol);
        });
        TintProperty.Changed.AddClassHandler<Chip>((c, _) => c.FollowTint());
    }

    public Chip()
    {
        HorizontalAlignment = HorizontalAlignment.Left;
        VerticalAlignment = VerticalAlignment.Top;
        Padding = new Thickness(8, 4);
        CornerRadius = new CornerRadius(999);
        Child = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 4, Children = { _icon, _text } };
        FollowTint();
    }

    public string? Text { get => GetValue(TextProperty); set => SetValue(TextProperty, value); }

    /// <summary>An SF Symbol name; none draws no icon.</summary>
    public string? Symbol { get => GetValue(SymbolProperty); set => SetValue(SymbolProperty, value); }

    /// <summary>The palette name (Cyan, Violet, Green, ...) of the text, icon and the 0.14 capsule; null is the secondary tone.</summary>
    public string? Tint { get => GetValue(TintProperty); set => SetValue(TintProperty, value); }

    private void FollowTint()
    {
        _tintBinding?.Dispose();
        var name = Tint ?? "Secondary";
        var fill = ThemeTint.Bind(this, BackgroundProperty, name, 0.14);
        var text = ThemeTint.BindBrush(_text, AppText.ForegroundProperty, name);
        var icon = ThemeTint.BindBrush(_icon, Icon.ForegroundProperty, name);
        _tintBinding = new Release(fill, text, icon);
    }

    private sealed class Release(params IDisposable[] parts) : IDisposable
    {
        public void Dispose()
        {
            foreach (var part in parts) part.Dispose();
        }
    }
}
