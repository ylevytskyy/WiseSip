using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Documents;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Threading;
using Demo.Design;
using Demo.Tests.Look;
using Xunit;

namespace Demo.Tests.Design;

public class IconTests
{
    private static (int Lit, int Red) Draw(Icon icon, int box)
    {
        icon.HorizontalAlignment = HorizontalAlignment.Center;
        icon.VerticalAlignment = VerticalAlignment.Center;
        var window = new Window { Width = box, Height = box, Background = Brushes.Black, Content = icon };
        window.Show();
        Dispatcher.UIThread.RunJobs();
        AvaloniaHeadlessPlatform.ForceRenderTimerTick();
        using var frame = window.CaptureRenderedFrame() ?? throw new InvalidOperationException("no frame");
        var rgba = LookCompare.ToRgba(frame, out var width, out var height);
        window.Close();
        int lit = 0, red = 0;
        for (var i = 0; i < width * height; i++)
        {
            if (rgba[i * 4] > 128) lit++;
            if (rgba[i * 4] > 128 && rgba[i * 4 + 1] < 60 && rgba[i * 4 + 2] < 60) red++;
        }
        return (lit, red);
    }

    [AvaloniaFact(DisplayName = "Icon phone.fill at 14 is a 14 by 14 box that draws glyph pixels in its Foreground")]
    public void DrawsInTheForeground()
    {
        var icon = new Icon { Symbol = "phone.fill", Size = 14, Foreground = Brushes.Red };
        icon.Measure(Size.Infinity);
        Assert.Equal(new Size(14, 14), icon.DesiredSize);
        var (lit, red) = Draw(icon, 40);
        Assert.True(lit > 20, $"only {lit} lit pixels");
        Assert.Equal(lit, red);
    }

    [AvaloniaFact(DisplayName = "the glyph is the Material Design Icons one, not the system font's replacement character")]
    public void UsesTheIconFont()
    {
        var phone = Draw(new Icon { Symbol = "phone.fill", Size = 36, Foreground = Brushes.White }, 60).Lit;
        var other = Draw(new Icon { Symbol = "video.fill", Size = 36, Foreground = Brushes.White }, 60).Lit;
        Assert.True(phone > 200, $"phone.fill drew {phone} pixels");
        Assert.NotEqual(phone, other);
    }

    [AvaloniaFact(DisplayName = "an icon with no foreground takes the inherited text foreground")]
    public void InheritsTheForeground()
    {
        var holder = new Border { Child = new Icon { Symbol = "phone.fill", Size = 36 } };
        TextElement.SetForeground(holder, Brushes.Red);
        var (lit, red) = Draw2(holder);
        Assert.True(lit > 200 && red == lit, $"lit {lit}, red {red}");
    }

    private static (int, int) Draw2(Border holder)
    {
        holder.HorizontalAlignment = HorizontalAlignment.Center;
        holder.VerticalAlignment = VerticalAlignment.Center;
        var window = new Window { Width = 60, Height = 60, Background = Brushes.Black, Content = holder };
        window.Show();
        Dispatcher.UIThread.RunJobs();
        AvaloniaHeadlessPlatform.ForceRenderTimerTick();
        using var frame = window.CaptureRenderedFrame() ?? throw new InvalidOperationException("no frame");
        var rgba = LookCompare.ToRgba(frame, out var width, out var height);
        window.Close();
        int lit = 0, red = 0;
        for (var i = 0; i < width * height; i++)
        {
            if (rgba[i * 4] > 128) lit++;
            if (rgba[i * 4] > 128 && rgba[i * 4 + 1] < 60 && rgba[i * 4 + 2] < 60) red++;
        }
        return (lit, red);
    }
}
