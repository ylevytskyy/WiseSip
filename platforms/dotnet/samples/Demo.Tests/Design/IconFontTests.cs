using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Threading;
using Demo.Core.Design;
using Demo.Tests.Look;
using Xunit;

namespace Demo.Tests.Design;

public class IconFontTests
{
    [AvaloniaFact(DisplayName = "FontManager resolves the Material Design Icons family from the embedded Assets/Fonts folder")]
    public void FontManagerResolvesTheEmbeddedFamily()
    {
        var typeface = new Typeface(new FontFamily(IconTable.FontUri));
        Assert.True(FontManager.Current.TryGetGlyphTypeface(typeface, out var resolved), "no glyph typeface for " + IconTable.FontUri);
        // A fallback to the system font would also resolve, so the family name is what proves the embedded file was found.
        Assert.Equal(IconTable.FontFamilyName, resolved.FamilyName);
    }

    [AvaloniaFact(DisplayName = "a TextBlock with Glyph(phone.fill) draws a non-background pixel")]
    public void GlyphDrawsInk()
    {
        var text = new TextBlock
        {
            Text = IconTable.Glyph("phone.fill"),
            FontFamily = new FontFamily(IconTable.FontUri),
            FontSize = 48,
            Foreground = Brushes.White,
            HorizontalAlignment = HorizontalAlignment.Center,
            VerticalAlignment = VerticalAlignment.Center,
        };
        var window = new Window { Width = 120, Height = 120, Background = Brushes.Black, Content = text };
        window.Show();
        Dispatcher.UIThread.RunJobs();
        AvaloniaHeadlessPlatform.ForceRenderTimerTick();
        using var frame = window.CaptureRenderedFrame() ?? throw new InvalidOperationException("the headless window drew no frame");
        var rgba = LookCompare.ToRgba(frame, out var width, out var height);
        window.Close();

        var lit = 0;
        for (var i = 0; i < width * height; i++)
            if (rgba[i * 4] > 128 && rgba[i * 4 + 1] > 128 && rgba[i * 4 + 2] > 128) lit++;
        // A 48 px phone glyph covers several hundred pixels; the .notdef box or no glyph at all would not look like this, and black is the background.
        Assert.True(lit > 200, $"only {lit} light pixels on a black background");
    }
}
