using Avalonia;
using Avalonia.Controls;
using Avalonia.Layout;
using Demo.Core.Design;

namespace Demo.Design;

/// <summary>Compact section header with an optional trailing badge or count (components.tsx SectionHeader).</summary>
public class SectionHeader : Grid
{
    public static readonly StyledProperty<string?> TitleProperty = AvaloniaProperty.Register<SectionHeader, string?>(nameof(Title));
    public static readonly StyledProperty<string?> TrailingProperty = AvaloniaProperty.Register<SectionHeader, string?>(nameof(Trailing));
    public static readonly StyledProperty<string?> TrailingTintProperty = AvaloniaProperty.Register<SectionHeader, string?>(nameof(TrailingTint));

    private readonly AppText _title = new() { Size = 11, Weight = Tokens.Weight.Semibold, Tone = AppTextTone.Secondary, VerticalAlignment = VerticalAlignment.Center };
    private readonly AppText _trailing = new() { Size = 10, Weight = Tokens.Weight.Semibold, Tone = AppTextTone.Secondary, VerticalAlignment = VerticalAlignment.Center };
    private IDisposable? _tint;

    static SectionHeader()
    {
        TitleProperty.Changed.AddClassHandler<SectionHeader>((h, _) => h._title.Text = h.Title);
        TrailingProperty.Changed.AddClassHandler<SectionHeader>((h, _) =>
        {
            h._trailing.Text = h.Trailing;
            h._trailing.IsVisible = !string.IsNullOrEmpty(h.Trailing);
        });
        TrailingTintProperty.Changed.AddClassHandler<SectionHeader>((h, _) => h.FollowTint());
    }

    public SectionHeader()
    {
        ColumnDefinitions = new ColumnDefinitions("Auto,*,Auto");
        _trailing.IsVisible = false;
        _trailing.Margin = new Thickness(Tokens.Spacing.Xs, 0, 0, 0);
        SetColumn(_trailing, 2);
        Children.Add(_title);
        Children.Add(_trailing);
    }

    public string? Title { get => GetValue(TitleProperty); set => SetValue(TitleProperty, value); }

    public string? Trailing { get => GetValue(TrailingProperty); set => SetValue(TrailingProperty, value); }

    /// <summary>The palette name (Red, Amber, ...) of the trailing text; null keeps the secondary tone.</summary>
    public string? TrailingTint { get => GetValue(TrailingTintProperty); set => SetValue(TrailingTintProperty, value); }

    private void FollowTint()
    {
        _tint?.Dispose();
        _tint = null;
        if (TrailingTint is { } name) _tint = ThemeTint.BindBrush(_trailing, AppText.ForegroundProperty, name);
        else _trailing.ClearValue(AppText.ForegroundProperty);
    }
}
