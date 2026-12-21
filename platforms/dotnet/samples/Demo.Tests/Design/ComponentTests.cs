using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Styling;
using Avalonia.Threading;
using Avalonia.VisualTree;
using Demo.Core.Design;
using Demo.Design;
using Demo.Design.Controls;
using Demo.Tests.Look;
using Xunit;

namespace Demo.Tests.Design;

// design/components.tsx PrimaryButton, SecondaryButton, Field, PulseRings; view/stage/surface.tsx StageGlass; each alone on a panel colour.
public class ComponentTests
{
    private static readonly Palette Dark = Palettes.Dark;
    private static readonly Color PanelColor = ThemeResources.ColorOf(Dark.Panel);

    private sealed class Shot(byte[] rgba, int width, Window window) : IDisposable
    {
        public Window Window { get; } = window;

        public (double R, double G, double B) At(int x, int y)
        {
            var i = (y * width + x) * 4;
            return (rgba[i], rgba[i + 1], rgba[i + 2]);
        }

        public void Dispose() => Window.Close();
    }

    // Opens the app once (it installs the theme dictionaries), then draws the control in a window of its own.
    private static Shot Draw(Control control, int width, int height, Color? background = null, HorizontalAlignment h = HorizontalAlignment.Left, VerticalAlignment v = VerticalAlignment.Top)
    {
        control.HorizontalAlignment = h;
        control.VerticalAlignment = v;
        var window = new Window
        {
            Width = width, Height = height, RequestedThemeVariant = ThemeVariant.Dark,
            Background = new SolidColorBrush(background ?? PanelColor), Content = control,
        };
        window.Show();
        Dispatcher.UIThread.RunJobs();
        AvaloniaHeadlessPlatform.ForceRenderTimerTick();
        using var frame = window.CaptureRenderedFrame() ?? throw new InvalidOperationException("no frame");
        var rgba = LookCompare.ToRgba(frame, out var w, out _);
        return new Shot(rgba, w, window);
    }

    // One headless frame. The dispatcher promotes its due timers (the one that drives the animation clock) only after it runs a job,
    // so a queued job goes in with each frame; an empty RunJobs leaves the clock still.
    private static void PumpFrame()
    {
        Dispatcher.UIThread.Post(() => { }, DispatcherPriority.Background);
        Dispatcher.UIThread.RunJobs();
        AvaloniaHeadlessPlatform.ForceRenderTimerTick();
    }

    private static (double R, double G, double B) Over((double R, double G, double B) under, Rgba over, double alpha) =>
        (under.R * (1 - alpha) + over.R * alpha, under.G * (1 - alpha) + over.G * alpha, under.B * (1 - alpha) + over.B * alpha);

    private static double Alpha(Rgba c) => Math.Round(c.A * 255, MidpointRounding.AwayFromZero) / 255;

    private static (double, double, double) Panel => (PanelColor.R, PanelColor.G, PanelColor.B);

    private static void Near((double R, double G, double B) expected, (double R, double G, double B) actual, double tolerance, string what) =>
        Assert.True(Math.Abs(expected.R - actual.R) <= tolerance && Math.Abs(expected.G - actual.G) <= tolerance && Math.Abs(expected.B - actual.B) <= tolerance,
            $"{what}: expected ({expected.R:0},{expected.G:0},{expected.B:0}), drawn ({actual.R:0},{actual.G:0},{actual.B:0})");

    // describe: PrimaryButton
    [AvaloniaFact(DisplayName = "a primary button is 34 high")]
    public void PrimaryIs34High()
    {
        using var open = LookHarness.Open("idle");
        var button = new PrimaryButton { Title = "Call", Symbol = "phone.fill" };
        using var shot = Draw(button, 300, 100);
        Assert.Equal(34, button.Bounds.Height);
    }

    [AvaloniaFact(DisplayName = "a primary button fills with the brand gradient from its top-leading to its bottom-trailing corner")]
    public void PrimaryGradient()
    {
        using var open = LookHarness.Open("idle");
        var button = new PrimaryButton { Title = "Call", Width = 120 };
        using var shot = Draw(button, 300, 100);
        double w = 120, h = 34;
        (double, double, double) Expected(int x, int y)
        {
            var t = ((x + 0.5) * w + (y + 0.5) * h) / (w * w + h * h);
            var a = Dark.Brand[0];
            var b = Dark.Brand[1];
            return (a.R + (b.R - a.R) * t, a.G + (b.G - a.G) * t, a.B + (b.B - a.B) * t);
        }
        Near(Expected(4, 4), shot.At(4, 4), 5, "top-leading corner");
        Near(Expected(115, 29), shot.At(115, 29), 5, "bottom-trailing corner");
    }

    [AvaloniaFact(DisplayName = "a disabled primary button is drawn at 0.45 opacity")]
    public void PrimaryDisabled()
    {
        using var open = LookHarness.Open("idle");
        var enabled = new PrimaryButton { Title = "Call", Width = 120 };
        using var on = Draw(enabled, 300, 100);
        var off = new PrimaryButton { Title = "Call", Width = 120, IsEnabled = false };
        using var shot = Draw(off, 300, 100);
        var e = on.At(5, 17);
        Assert.NotEqual(Math.Round(Panel.Item1), Math.Round(e.R));
        var expected = (Panel.Item1 * 0.55 + e.R * 0.45, Panel.Item2 * 0.55 + e.G * 0.45, Panel.Item3 * 0.55 + e.B * 0.45);
        Near(expected, shot.At(5, 17), 3, "disabled over the panel");
    }

    // describe: SecondaryButton
    [AvaloniaFact(DisplayName = "a destructive secondary button is red at 0.12 over the panel with a red 0.28 border")]
    public void SecondaryDestructive()
    {
        using var open = LookHarness.Open("idle");
        var button = new SecondaryButton { Title = "Unregister", Destructive = true, Width = 140 };
        using var shot = Draw(button, 300, 100);
        Assert.Equal(34, button.Bounds.Height);
        var fill = Over(Panel, Dark.Red, 31 / 255.0);
        Near(fill, shot.At(6, 17), 3, "fill");
        Near(Over(fill, Dark.Red, 71 / 255.0), shot.At(70, 0), 3, "border");
    }

    // describe: Field
    [AvaloniaFact(DisplayName = "a field box is at least 30 high and a label sits above it with a 4 gap")]
    public void FieldMinHeight()
    {
        using var open = LookHarness.Open("idle");
        var bare = new FieldBox { Width = 200 };
        bare.Measure(new Size(200, double.PositiveInfinity));
        Assert.Equal(30, bare.DesiredSize.Height);
        var labelled = new FieldBox { Width = 200, Label = "Name" };
        labelled.Measure(new Size(200, double.PositiveInfinity));
        // caption line 12 (calibration of a size 10 text) + 4 + 30
        Assert.Equal(46, labelled.DesiredSize.Height);
    }

    [AvaloniaFact(DisplayName = "a field box grows with its content and indents it past the leading symbol")]
    public void FieldGrowsAndIndents()
    {
        using var open = LookHarness.Open("idle");
        var content = new Border { Height = 50, HorizontalAlignment = HorizontalAlignment.Stretch };
        var field = new FieldBox { Width = 200, Symbol = "phone.fill", Content = content };
        using var shot = Draw(field, 300, 100);
        Assert.Equal(52, field.Bounds.Height);
        // border 1 + padding 8 + a 14 box + gap 6
        Assert.Equal(29, content.TranslatePoint(default, field)!.Value.X);
    }

    [AvaloniaFact(DisplayName = "a field with an error draws a red border and the error caption below the box")]
    public void FieldError()
    {
        using var open = LookHarness.Open("idle");
        var field = new FieldBox { Width = 200, Error = "Required" };
        using var shot = Draw(field, 300, 100);
        Near((Dark.Red.R, Dark.Red.G, Dark.Red.B), shot.At(100, 0), 3, "border");
        var caption = field.GetVisualDescendants().OfType<AppText>().Single(t => t.Text == "Required");
        Assert.Equal(34, caption.TranslatePoint(default, field)!.Value.Y);
        Assert.Equal(46, field.Bounds.Height);
        using var calm = Draw(new FieldBox { Width = 200 }, 300, 100);
        Assert.NotEqual(Math.Round(Dark.Red.R * 1.0), Math.Round(calm.At(100, 0).R));
    }

    // describe: PulseRings
    [AvaloniaFact(DisplayName = "still pulse rings stand at a third of the way out: scale 1, 1.3, 1.6 and opacity 0.8, 0.53, 0.27")]
    public void StillRings()
    {
        using var open = LookHarness.Open("idle");
        var rings = new PulseRings { Color = Colors.White, Size = 100, Animated = false };
        using var shot = Draw(rings, 300, 300, Colors.Black, HorizontalAlignment.Center, VerticalAlignment.Center);
        // The white ring is drawn at half its alpha, then at the ring's opacity; the border is 2 wide, scaled with the ring.
        void Level(int offset, double expected) =>
            Assert.True(Math.Abs(shot.At(150 + offset, 150).R - expected) <= 6, $"offset {offset}: expected {expected}, drawn {shot.At(150 + offset, 150).R}");
        Level(49, 255 * 0.5 * 0.8);
        Level(63, 255 * 0.5 * 0.8 * (2.0 / 3));
        Level(78, 255 * 0.5 * 0.8 * (1.0 / 3));
        Level(55, 0);
        Level(70, 0);
        Level(85, 0);
    }

    [AvaloniaFact(DisplayName = "animated pulse rings leave their start on their own")]
    public void AnimatedRingsMove()
    {
        using var open = LookHarness.Open("idle");
        var rings = new PulseRings { Color = Colors.White, Size = 100, Animated = true };
        using var shot = Draw(rings, 300, 300, Colors.Black, HorizontalAlignment.Center, VerticalAlignment.Center);
        // Ring 0 starts at once (opacity 0.8, scale 1; the first frame of Draw has moved it a little) and keeps leaving: its opacity falls on three separate frames, not just once.
        double Opacity() => rings.GetVisualDescendants().OfType<Border>().First().Opacity;
        var until = DateTime.UtcNow + TimeSpan.FromSeconds(3);
        var seen = new List<double> { Opacity() };
        while (seen.Count < 4 && DateTime.UtcNow < until)
        {
            Thread.Sleep(20);
            PumpFrame();
            if (Opacity() < seen[^1] - 1e-9) seen.Add(Opacity());
        }
        Assert.True(seen.Count == 4, $"ring 0 did not keep moving within 3 s: opacities {string.Join(", ", seen)}");
        Assert.True(seen[0] > 0.7, $"ring 0 did not start near 0.8: {seen[0]}");
    }

    [AvaloniaFact(DisplayName = "animated pulse rings loop without the run-once animation API")]
    public void AnimatedRingsDoNotUseRun()
    {
        using var open = LookHarness.Open("idle");
        var thrown = new List<string>();
        void OnThrown(object? sender, System.Runtime.ExceptionServices.FirstChanceExceptionEventArgs e)
        {
            if (e.Exception.Message.Contains("Looping animations")) lock (thrown) thrown.Add(e.Exception.Message);
        }
        AppDomain.CurrentDomain.FirstChanceException += OnThrown;
        try
        {
            var rings = new PulseRings { Color = Colors.White, Size = 100, Animated = true };
            using var shot = Draw(rings, 300, 300, Colors.Black, HorizontalAlignment.Center, VerticalAlignment.Center);
            for (var i = 0; i < 5; i++)
            {
                Thread.Sleep(20);
                PumpFrame();
            }
            GC.Collect();
            GC.WaitForPendingFinalizers();
        }
        finally
        {
            AppDomain.CurrentDomain.FirstChanceException -= OnThrown;
        }
        Assert.Empty(thrown);
    }

    // describe: StageGlass
    [AvaloniaFact(DisplayName = "a flat stage glass draws no fill and no outline")]
    public void GlassFlat()
    {
        using var open = LookHarness.Open("idle");
        var glass = new StageGlass { Radius = 12, Content = new Border { Width = 100, Height = 60 } };
        Surface.SetIsFlat(glass, true);
        using var shot = Draw(glass, 300, 200);
        Near(Panel, shot.At(50, 30), 1, "inside");
        Near(Panel, shot.At(50, 0), 1, "top edge");
        Assert.Equal(new Size(100, 60), glass.Bounds.Size);
    }

    [AvaloniaFact(DisplayName = "a glass stage glass draws the fill and a 1 px outline inside its bounds that takes no room")]
    public void GlassDrawn()
    {
        using var open = LookHarness.Open("idle");
        var inner = new Border { Width = 100, Height = 60 };
        var glass = new StageGlass { Radius = 12, Content = inner };
        using var shot = Draw(glass, 300, 200);
        var fill = Over(Panel, Dark.Glass, Alpha(Dark.Glass));
        Near(fill, shot.At(50, 30), 2, "fill");
        Near(Over(fill, Dark.Hairline, Alpha(Dark.Hairline)), shot.At(50, 0), 2, "outline");
        Near(Panel, shot.At(50, 60), 1, "below the bounds");
        Assert.Equal(new Rect(0, 0, 100, 60), inner.Bounds);
        Assert.Equal(new Size(100, 60), glass.Bounds.Size);
    }

    [AvaloniaFact(DisplayName = "a glass panel has a 1 px border that takes room")]
    public void GlassPanelBorder()
    {
        using var open = LookHarness.Open("idle");
        var inner = new Border { Width = 100, Height = 60 };
        var glass = new Glass { Radius = 12, Content = inner };
        using var shot = Draw(glass, 300, 200);
        Assert.Equal(new Size(102, 62), glass.Bounds.Size);
        Assert.Equal(new Point(1, 1), inner.TranslatePoint(default, glass));
        Assert.Equal(new Size(100, 60), inner.Bounds.Size);
        Near(Over(Panel, Dark.Glass, Alpha(Dark.Glass)), shot.At(50, 30), 2, "fill");
    }
}
