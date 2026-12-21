using System.Globalization;

namespace Demo.Core.Design;

/// <summary>An 8-bit colour with alpha; <see cref="ToCss"/> gives the same rgba text as design/palette.ts.</summary>
public readonly record struct Rgba(byte R, byte G, byte B, double A)
{
    /// <summary>From the 0...1 channels the Swift ThemePalette is written in (palette.ts rgba()).</summary>
    public static Rgba FromUnit(double r, double g, double b, double a = 1) => new(Channel(r), Channel(g), Channel(b), a);

    public static Rgba White(double a) => FromUnit(1, 1, 1, a);

    public static Rgba Black(double a) => FromUnit(0, 0, 0, a);

    // JS Math.round: halves go up.
    static byte Channel(double c) => (byte)Math.Floor(c * 255 + 0.5);

    static string Number(double v) => v.ToString("R", CultureInfo.InvariantCulture);

    public string ToCss() =>
        "rgba(" + R.ToString(CultureInfo.InvariantCulture) + "," + G.ToString(CultureInfo.InvariantCulture) + ","
        + B.ToString(CultureInfo.InvariantCulture) + "," + Number(A) + ")";

    /// <summary>The same colour at another opacity (palette.ts withOpacity: alpha * opacity, three decimals).</summary>
    public Rgba WithOpacity(double opacity) => this with { A = Math.Floor(A * opacity * 1000 + 0.5) / 1000 };
}

/// <summary>Semantic colours for one appearance; ported from the Swift ThemePalette.</summary>
public sealed record Palette(
    ThemeMode Scheme,
    Rgba Stage,
    Rgba Panel,
    Rgba Card,
    Rgba CardHover,
    Rgba Input,
    Rgba Hairline,
    Rgba ControlFill,
    Rgba Violet,
    Rgba Cyan,
    Rgba Green,
    Rgba Red,
    Rgba Amber,
    /// <summary>Brand gradient colours, top-leading to bottom-trailing.</summary>
    Rgba[] Brand,
    Rgba StageText,
    Rgba StageSecondaryText,
    Rgba Primary,
    Rgba Secondary,
    Rgba Tertiary,
    Rgba Gray,
    /// <summary>Stand-in for the glass material, tuned against the reference pictures.</summary>
    Rgba Glass);

public static class Palettes
{
    public static Palette Dark { get; } = new(
        ThemeMode.Dark,
        Stage: Rgba.FromUnit(0.035, 0.04, 0.065),
        Panel: Rgba.FromUnit(0.07, 0.075, 0.105),
        Card: Rgba.White(0.055),
        CardHover: Rgba.White(0.09),
        Input: Rgba.Black(0.28),
        Hairline: Rgba.White(0.09),
        ControlFill: Rgba.White(0.09),
        Violet: Rgba.FromUnit(0.51, 0.43, 1.0),
        Cyan: Rgba.FromUnit(0.16, 0.82, 0.94),
        Green: Rgba.FromUnit(0.2, 0.8, 0.4),
        Red: Rgba.FromUnit(1.0, 0.29, 0.26),
        Amber: Rgba.FromUnit(1.0, 0.72, 0.22),
        Brand: [Rgba.FromUnit(0.51, 0.43, 1.0), Rgba.FromUnit(0.16, 0.82, 0.94)],
        StageText: Rgba.White(0.95),
        StageSecondaryText: Rgba.White(0.62),
        Primary: Rgba.White(0.85),
        Secondary: Rgba.White(0.55),
        Tertiary: Rgba.White(0.25),
        Gray: Rgba.FromUnit(0.557, 0.557, 0.576),
        Glass: Rgba.White(0.1));

    public static Palette Light { get; } = new(
        ThemeMode.Light,
        Stage: Rgba.FromUnit(0.945, 0.952, 0.972),
        Panel: Rgba.FromUnit(0.975, 0.978, 0.99),
        Card: Rgba.White(0.88),
        CardHover: Rgba.Black(0.05),
        Input: Rgba.Black(0.045),
        Hairline: Rgba.Black(0.1),
        ControlFill: Rgba.Black(0.065),
        Violet: Rgba.FromUnit(0.4, 0.31, 0.9),
        Cyan: Rgba.FromUnit(0.04, 0.58, 0.72),
        Green: Rgba.FromUnit(0.1, 0.62, 0.28),
        Red: Rgba.FromUnit(0.84, 0.17, 0.16),
        Amber: Rgba.FromUnit(0.78, 0.48, 0.02),
        Brand: [Rgba.FromUnit(0.4, 0.31, 0.9), Rgba.FromUnit(0.04, 0.58, 0.72)],
        StageText: Rgba.Black(0.88),
        StageSecondaryText: Rgba.Black(0.58),
        Primary: Rgba.Black(0.85),
        Secondary: Rgba.Black(0.5),
        Tertiary: Rgba.Black(0.26),
        Gray: Rgba.FromUnit(0.557, 0.557, 0.576),
        Glass: Rgba.White(0.55));

    public static Palette For(ThemeMode mode) => mode == ThemeMode.Light ? Light : Dark;
}
