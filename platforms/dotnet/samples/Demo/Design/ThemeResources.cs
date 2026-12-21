using System.ComponentModel;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Media;
using Avalonia.Styling;
using Demo.Core.Design;
using Demo.Launch;

namespace Demo.Design;

/// <summary>
/// The palette as theme resources: <c>Color.&lt;Name&gt;</c> and <c>Brush.&lt;Name&gt;</c> for every member of the Core <see cref="Palette"/>,
/// plus <c>Brush.Brand</c>, in a Dark and a Light theme dictionary of the application. Views use {DynamicResource Brush.X}.
/// </summary>
public static class ThemeResources
{
    private static Token? _current;

    /// <summary>
    /// Puts both dictionaries into the application's resources and keeps <see cref="Application.RequestedThemeVariant"/> on the
    /// launch's theme. A later install replaces the earlier one; disposing a token stops following its launch.
    /// </summary>
    public static IDisposable Install(Application app, AppLaunch launch)
    {
        _current?.Dispose();
        app.Resources.ThemeDictionaries[ThemeVariant.Dark] = Build(Palettes.Dark);
        app.Resources.ThemeDictionaries[ThemeVariant.Light] = Build(Palettes.Light);
        var token = new Token(app, launch);
        _current = token;
        return token;
    }

    public static ThemeVariant VariantOf(ThemeMode mode) => mode == ThemeMode.Light ? ThemeVariant.Light : ThemeVariant.Dark;

    /// <summary>The Avalonia colour of a palette colour: the alpha as an 8-bit channel, rounded as the browser does.</summary>
    public static Color ColorOf(Rgba c) => Color.FromArgb((byte)Math.Round(c.A * 255, MidpointRounding.AwayFromZero), c.R, c.G, c.B);

    private static ResourceDictionary Build(Palette p)
    {
        var dictionary = new ResourceDictionary();
        void Add(string name, Rgba rgba)
        {
            var color = ColorOf(rgba);
            dictionary["Color." + name] = color;
            dictionary["Brush." + name] = new SolidColorBrush(color);
        }
        Add("Stage", p.Stage);
        Add("Panel", p.Panel);
        Add("Card", p.Card);
        Add("CardHover", p.CardHover);
        Add("Input", p.Input);
        Add("Hairline", p.Hairline);
        Add("ControlFill", p.ControlFill);
        Add("Violet", p.Violet);
        Add("Cyan", p.Cyan);
        Add("Green", p.Green);
        Add("Red", p.Red);
        Add("Amber", p.Amber);
        Add("StageText", p.StageText);
        Add("StageSecondaryText", p.StageSecondaryText);
        Add("Primary", p.Primary);
        Add("Secondary", p.Secondary);
        Add("Tertiary", p.Tertiary);
        Add("Gray", p.Gray);
        Add("Glass", p.Glass);
        dictionary["Brush.Brand"] = new LinearGradientBrush
        {
            StartPoint = new RelativePoint(0, 0, RelativeUnit.Relative),
            EndPoint = new RelativePoint(1, 1, RelativeUnit.Relative),
            GradientStops = [new GradientStop(ColorOf(p.Brand[0]), 0), new GradientStop(ColorOf(p.Brand[1]), 1)],
        };
        return dictionary;
    }

    private sealed class Token : IDisposable
    {
        private readonly Application _app;
        private readonly AppLaunch _launch;
        private bool _disposed;

        public Token(Application app, AppLaunch launch)
        {
            _app = app;
            _launch = launch;
            launch.PropertyChanged += OnChanged;
            Apply();
        }

        private void OnChanged(object? sender, PropertyChangedEventArgs e)
        {
            if (e.PropertyName == nameof(AppLaunch.Theme)) Apply();
        }

        private void Apply() => _app.RequestedThemeVariant = VariantOf(_launch.Theme);

        public void Dispose()
        {
            if (_disposed) return;
            _disposed = true;
            _launch.PropertyChanged -= OnChanged;
            if (ReferenceEquals(_current, this)) _current = null;
        }
    }
}
