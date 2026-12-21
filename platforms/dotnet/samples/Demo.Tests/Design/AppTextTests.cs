using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Avalonia.Media;
using Avalonia.Styling;
using Demo.Core.Kit;
using Demo.Design;
using Demo.Tests.Look;
using Xunit;
using Weight = Demo.Core.Design.Tokens.Weight;

namespace Demo.Tests.Design;

public class AppTextTests
{
    private static double HeightOf(double size, Weight weight = Weight.Regular)
    {
        var text = new AppText { Text = "Hamburgefonstiv", Size = size, Weight = weight };
        text.Measure(Size.Infinity);
        return text.DesiredSize.Height;
    }

    // CSS "normal" line heights of the SF system font, from specs/dotnet-demo/m3-text-calibration.md (round(ascent) + round(descent)).
    [AvaloniaTheory(DisplayName = "an AppText of this size is as high as the browser's normal line")]
    [InlineData(8.32, 10)]
    [InlineData(10, 12)]
    [InlineData(11, 13)]
    [InlineData(12, 15)]
    [InlineData(13, 16)]
    [InlineData(14, 17)]
    [InlineData(17, 20)]
    [InlineData(21.84, 26)]
    [InlineData(24, 28)]
    [InlineData(26, 30)]
    public void LineHeightFollowsTheCalibration(double size, double expected) => Assert.Equal(expected, HeightOf(size));

    [AvaloniaFact(DisplayName = "the four weights map to the four named Avalonia weights")]
    public void WeightsMap()
    {
        Assert.Equal(FontWeight.Normal, new AppText { Weight = Weight.Regular }.FontWeight);
        Assert.Equal(FontWeight.Medium, new AppText { Weight = Weight.Medium }.FontWeight);
        Assert.Equal(FontWeight.SemiBold, new AppText { Weight = Weight.Semibold }.FontWeight);
        Assert.Equal(FontWeight.Bold, new AppText { Weight = Weight.Bold }.FontWeight);
    }

    [AvaloniaTheory(DisplayName = "letter spacing is the tracking plus the measured correction of the style")]
    [InlineData(10, Weight.Regular, 0, 0.1)]
    [InlineData(14, Weight.Regular, 0, -0.1)]
    [InlineData(12, Weight.Medium, 0, 0.05)]
    [InlineData(21.84, Weight.Medium, 0, 0)]
    [InlineData(13, Weight.Semibold, 0, 0.3)]
    [InlineData(8.32, Weight.Semibold, 1, 1.3)]
    [InlineData(17, Weight.Bold, 0, -0.1)]
    [InlineData(26, Weight.Bold, 0, 0.75)]
    public void LetterSpacing(double size, Weight weight, double tracking, double expected) =>
        Assert.Equal(expected, new AppText { Size = size, Weight = weight, Tracking = tracking }.LetterSpacing, 6);

    [AvaloniaTheory(DisplayName = "the optical size is the font size held between 17 and 28")]
    [InlineData(10, "opsz=17")]
    [InlineData(17, "opsz=17")]
    [InlineData(21.84, "opsz=21.84")]
    [InlineData(26, "opsz=26")]
    [InlineData(40, "opsz=28")]
    public void OpticalSize(double size, string expected)
    {
        var variations = new AppText { Size = size }.FontVariations;
        Assert.NotNull(variations);
        var axis = Assert.Single(variations!.Variations);
        Assert.Equal("opsz", axis.Tag.ToString());
        Assert.Equal(double.Parse(expected[5..], System.Globalization.CultureInfo.InvariantCulture), axis.Value, 3);
    }

    [AvaloniaFact(DisplayName = "mono text is Menlo, rounded and plain text keep the system font")]
    public void Families()
    {
        Assert.Equal("Menlo", new AppText { Mono = true }.FontFamily.Name);
        var defaultFamily = new TextBlock().FontFamily;
        Assert.Equal(defaultFamily, new AppText { Rounded = true }.FontFamily);
        Assert.Equal(defaultFamily, new AppText().FontFamily);
    }

    [AvaloniaFact(DisplayName = "digits are tabular: 1111 and 0000 are equally wide")]
    public void DigitsAreTabular()
    {
        double Width(string s, bool digits)
        {
            var t = new AppText { Text = s, Size = 13, Digits = digits };
            t.Measure(Size.Infinity);
            return t.DesiredSize.Width;
        }
        Assert.NotEqual(Width("1111", false), Width("0000", false));
        Assert.Equal(Width("0000", true), Width("1111", true), 3);
    }

    [AvaloniaFact(DisplayName = "Lines limits the text to that many lines and ends the rest with an ellipsis")]
    public void LinesTrim()
    {
        var text = new AppText { Text = new string('w', 200), Size = 13, Lines = 1, Width = 100 };
        text.Measure(new Size(100, double.PositiveInfinity));
        Assert.Equal(16, text.DesiredSize.Height);
        Assert.Equal(TextTrimming.CharacterEllipsis, text.TextTrimming);
        var wrapped = new AppText { Text = new string('w', 200), Size = 13 };
        wrapped.Measure(new Size(100, double.PositiveInfinity));
        Assert.True(wrapped.DesiredSize.Height > 32, "unlimited text wraps like the browser's");
    }

    [AvaloniaFact(DisplayName = "the tone colours the text from the palette and follows the theme")]
    public void ToneFollowsTheTheme()
    {
        using var window = LookHarness.Open("idle");
        var text = new AppText { Text = "Tone", Tone = AppTextTone.Secondary };
        window.Window.Content = text;
        window.Pump();
        Assert.Equal(Color.FromArgb(140, 255, 255, 255), Assert.IsAssignableFrom<ISolidColorBrush>(text.Foreground).Color);
        window.Launch.SetTheme(ThemeChoice.Light);
        window.Pump();
        Assert.Equal(Color.FromArgb(128, 0, 0, 0), Assert.IsAssignableFrom<ISolidColorBrush>(text.Foreground).Color);
    }

    [AvaloniaFact(DisplayName = "a Foreground set on the text wins over the tone")]
    public void ForegroundWins()
    {
        using var window = LookHarness.Open("idle");
        var text = new AppText { Text = "Tone", Foreground = Brushes.Red };
        window.Window.Content = text;
        window.Pump();
        Assert.Same(Brushes.Red, text.Foreground);
    }
}
