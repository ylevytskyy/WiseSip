using Avalonia;
using Avalonia.Headless.XUnit;
using Avalonia.Media;
using Avalonia.Styling;
using Demo.Core.Design;
using Demo.Core.Kit;
using Demo.Design;
using Demo.Tests.Look;
using Xunit;

namespace Demo.Tests.Design;

public class ThemeResourcesTests
{
    private static Color Resource(string key, ThemeVariant variant)
    {
        Assert.True(Application.Current!.TryGetResource(key, variant, out var value), $"no resource {key} for {variant}");
        return value switch
        {
            Color c => c,
            ISolidColorBrush b => b.Color,
            _ => throw new InvalidCastException($"{key} is {value?.GetType().Name ?? "null"}"),
        };
    }

    [AvaloniaFact(DisplayName = "the Dark and Light theme dictionaries hold a Color and a Brush for every palette member")]
    public void EveryPaletteMemberIsAResource()
    {
        using var window = LookHarness.Open("idle");
        string[] names =
        [
            "Stage", "Panel", "Card", "CardHover", "Input", "Hairline", "ControlFill", "Violet", "Cyan", "Green", "Red", "Amber",
            "StageText", "StageSecondaryText", "Primary", "Secondary", "Tertiary", "Gray", "Glass",
        ];
        foreach (var variant in new[] { ThemeVariant.Dark, ThemeVariant.Light })
            foreach (var name in names)
            {
                var color = Resource("Color." + name, variant);
                Assert.Equal(color, Resource("Brush." + name, variant));
            }
    }

    [AvaloniaFact(DisplayName = "the dark panel colour is the Swift palette as 8-bit channels (18, 19, 27) and the light stage is (241, 243, 248)")]
    public void PaletteValuesAreTheSwiftOnes()
    {
        using var window = LookHarness.Open("idle");
        Assert.Equal(Color.FromRgb(18, 19, 27), Resource("Color.Panel", ThemeVariant.Dark));
        Assert.Equal(Color.FromRgb(241, 243, 248), Resource("Color.Stage", ThemeVariant.Light));
        // white at 9 %: alpha 0.09 * 255 = 22.95, rounded.
        Assert.Equal(Color.FromArgb(23, 255, 255, 255), Resource("Color.Hairline", ThemeVariant.Dark));
    }

    [AvaloniaFact(DisplayName = "Brush.Brand is a gradient from the first to the second brand colour, top-leading to bottom-trailing")]
    public void BrandIsAGradient()
    {
        using var window = LookHarness.Open("idle");
        Assert.True(Application.Current!.TryGetResource("Brush.Brand", ThemeVariant.Dark, out var value));
        var brush = Assert.IsAssignableFrom<ILinearGradientBrush>(value);
        Assert.Equal(new RelativePoint(0, 0, RelativeUnit.Relative), brush.StartPoint);
        Assert.Equal(new RelativePoint(1, 1, RelativeUnit.Relative), brush.EndPoint);
        Assert.Equal(Color.FromRgb(130, 110, 255), brush.GradientStops[0].Color);
        Assert.Equal(Color.FromRgb(41, 209, 240), brush.GradientStops[1].Color);
    }

    [AvaloniaFact(DisplayName = "the requested theme variant follows the launch's theme live")]
    public void VariantFollowsTheLaunch()
    {
        using var window = LookHarness.Open("idle");
        Assert.Equal(ThemeVariant.Dark, Application.Current!.RequestedThemeVariant);
        window.Launch.SetTheme(ThemeChoice.Light);
        Assert.Equal(ThemeVariant.Light, Application.Current!.RequestedThemeVariant);
        window.Launch.SetTheme(ThemeChoice.Dark);
        Assert.Equal(ThemeVariant.Dark, Application.Current!.RequestedThemeVariant);
    }
}
