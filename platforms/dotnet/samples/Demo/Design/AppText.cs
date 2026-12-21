using System.Globalization;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Data;
using Avalonia.Media;
using TokenWeight = Demo.Core.Design.Tokens.Weight;

namespace Demo.Design;

public enum AppTextTone { Primary, Secondary, Tertiary, Stage, StageSecondary }

/// <summary>
/// The text of design/components.tsx AppText, in the one place that owns the face: the system font (also for rounded: Chrome has no
/// rounded face), Menlo for mono, the four named weights, the optical size of the SF variable font and the letter spacing that
/// compensates the weight-independent advance widths (all measured, specs/dotnet-demo/m3-text-calibration.md). The line height is
/// the browser's "normal" for the size, so stacked layouts add up as in the reference. The tone is a palette brush followed live.
/// </summary>
public class AppText : TextBlock
{
    public static readonly StyledProperty<double> SizeProperty = AvaloniaProperty.Register<AppText, double>(nameof(Size), 13);
    public static readonly StyledProperty<TokenWeight> WeightProperty = AvaloniaProperty.Register<AppText, TokenWeight>(nameof(Weight), TokenWeight.Regular);
    public static readonly StyledProperty<AppTextTone> ToneProperty = AvaloniaProperty.Register<AppText, AppTextTone>(nameof(Tone), AppTextTone.Primary);
    public static readonly StyledProperty<bool> RoundedProperty = AvaloniaProperty.Register<AppText, bool>(nameof(Rounded));
    public static readonly StyledProperty<bool> DigitsProperty = AvaloniaProperty.Register<AppText, bool>(nameof(Digits));
    public static readonly StyledProperty<bool> MonoProperty = AvaloniaProperty.Register<AppText, bool>(nameof(Mono));
    public static readonly StyledProperty<double> TrackingProperty = AvaloniaProperty.Register<AppText, double>(nameof(Tracking));
    public static readonly StyledProperty<int> LinesProperty = AvaloniaProperty.Register<AppText, int>(nameof(Lines));

    private IDisposable? _toneSubscription;

    static AppText()
    {
        foreach (AvaloniaProperty property in new AvaloniaProperty[] { SizeProperty, WeightProperty, RoundedProperty, DigitsProperty, MonoProperty, TrackingProperty, LinesProperty })
            property.Changed.AddClassHandler<AppText>((text, _) => text.ApplyFace());
        ToneProperty.Changed.AddClassHandler<AppText>((text, _) => text.FollowTone());
    }

    public AppText()
    {
        ApplyFace();
        FollowTone();
    }

    protected override Type StyleKeyOverride => typeof(TextBlock);

    public double Size { get => GetValue(SizeProperty); set => SetValue(SizeProperty, value); }

    public TokenWeight Weight { get => GetValue(WeightProperty); set => SetValue(WeightProperty, value); }

    public AppTextTone Tone { get => GetValue(ToneProperty); set => SetValue(ToneProperty, value); }

    /// <summary>The rounded design: the system font here, as in the reference pictures.</summary>
    public bool Rounded { get => GetValue(RoundedProperty); set => SetValue(RoundedProperty, value); }

    /// <summary>monospacedDigit(): tabular figures.</summary>
    public bool Digits { get => GetValue(DigitsProperty); set => SetValue(DigitsProperty, value); }

    /// <summary>A monospaced face (Menlo).</summary>
    public bool Mono { get => GetValue(MonoProperty); set => SetValue(MonoProperty, value); }

    /// <summary>The letterSpacing of the TSX, in px; the calibration correction is added to it.</summary>
    public double Tracking { get => GetValue(TrackingProperty); set => SetValue(TrackingProperty, value); }

    /// <summary>numberOfLines: 0 is unlimited and wraps; a number limits and ends the rest with an ellipsis.</summary>
    public int Lines { get => GetValue(LinesProperty); set => SetValue(LinesProperty, value); }

    private void ApplyFace()
    {
        var size = Size;
        FontSize = size;
        FontWeight = AppTextMetrics.WeightOf(Weight);
        if (Mono) FontFamily = new FontFamily(AppTextMetrics.MonoFamily);
        else ClearValue(FontFamilyProperty);
        FontVariations = FontVariationSettings.Parse("opsz=" + AppTextMetrics.OpticalSize(size).ToString(CultureInfo.InvariantCulture));
        FontFeatures = Digits ? FontFeatureCollection.Parse("tnum") : null;
        LetterSpacing = Tracking + AppTextMetrics.SpacingCorrection(size, Weight);
        if (Mono) ClearValue(LineHeightProperty);
        else LineHeight = AppTextMetrics.LineHeight(size);
        if (Lines > 0)
        {
            MaxLines = Lines;
            TextTrimming = TextTrimming.CharacterEllipsis;
            TextWrapping = Lines == 1 ? TextWrapping.NoWrap : TextWrapping.Wrap;
        }
        else
        {
            MaxLines = 0;
            TextTrimming = TextTrimming.None;
            TextWrapping = TextWrapping.Wrap;
        }
    }

    // The tone is a palette brush at template priority: a Foreground set on the control wins over it, the control style does not.
    private void FollowTone()
    {
        _toneSubscription?.Dispose();
        var key = "Brush." + Tone switch
        {
            AppTextTone.Secondary => "Secondary",
            AppTextTone.Tertiary => "Tertiary",
            AppTextTone.Stage => "StageText",
            AppTextTone.StageSecondary => "StageSecondaryText",
            _ => "Primary",
        };
        _toneSubscription = this.Bind(ForegroundProperty, this.GetResourceObservable(key), BindingPriority.Template);
    }
}

/// <summary>The measured text rules of m3-text-calibration.md as pure functions.</summary>
public static class AppTextMetrics
{
    public const string MonoFamily = "Menlo";

    // SF design em 2048: ascent 1980, descent 432, no line gap; the browser rounds each to whole pixels.
    private const double Ascent = 1980, Descent = 432, Em = 2048;

    public static FontWeight WeightOf(TokenWeight weight) => weight switch
    {
        TokenWeight.Medium => FontWeight.Medium,
        TokenWeight.Semibold => FontWeight.SemiBold,
        TokenWeight.Bold => FontWeight.Bold,
        _ => FontWeight.Normal,
    };

    /// <summary>CSS "line-height: normal" of the SF system font at this size.</summary>
    public static double LineHeight(double size) =>
        Math.Round(Ascent * size / Em, MidpointRounding.AwayFromZero) + Math.Round(Descent * size / Em, MidpointRounding.AwayFromZero);

    /// <summary>The optical size the browser picks for SF: the font size, held between 17 and 28.</summary>
    public static double OpticalSize(double size) => Math.Clamp(size, 17, 28);

    /// <summary>
    /// The extra letter spacing (px) that makes the Avalonia advance widths (weight-independent) match Chrome's, measured per style;
    /// between measured sizes linear, beyond them held (UNMEASURED: bold below 17, regular above 14).
    /// </summary>
    public static double SpacingCorrection(double size, TokenWeight weight) => weight switch
    {
        TokenWeight.Regular => Interpolate(size, (10, 0.1), (11.5, 0.05), (14, -0.1)),
        TokenWeight.Medium => Interpolate(size, (12, 0.05), (21.84, 0)),
        TokenWeight.Semibold => 0.3,
        _ => Interpolate(size, (17, -0.1), (26, 0.75)),
    };

    private static double Interpolate(double x, params (double X, double Y)[] points)
    {
        if (x <= points[0].X) return points[0].Y;
        for (var i = 1; i < points.Length; i++)
            if (x <= points[i].X)
            {
                var (x0, y0) = points[i - 1];
                var (x1, y1) = points[i];
                return y0 + (y1 - y0) * (x - x0) / (x1 - x0);
            }
        return points[^1].Y;
    }
}
