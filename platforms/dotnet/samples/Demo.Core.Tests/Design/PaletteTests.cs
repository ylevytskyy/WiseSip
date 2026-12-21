using Demo.Core.Design;
using Xunit;

namespace Demo.Core.Tests.Design;

public class PaletteTests
{
    // Expected strings come from running node over platforms/expo/wise_sip_demo/src/design/palette.ts once.
    static readonly (string Name, Func<Palette, Rgba> Get, string Css)[] DarkExpected =
    [
        ("Stage", p => p.Stage, "rgba(9,10,17,1)"),
        ("Panel", p => p.Panel, "rgba(18,19,27,1)"),
        ("Card", p => p.Card, "rgba(255,255,255,0.055)"),
        ("CardHover", p => p.CardHover, "rgba(255,255,255,0.09)"),
        ("Input", p => p.Input, "rgba(0,0,0,0.28)"),
        ("Hairline", p => p.Hairline, "rgba(255,255,255,0.09)"),
        ("ControlFill", p => p.ControlFill, "rgba(255,255,255,0.09)"),
        ("Violet", p => p.Violet, "rgba(130,110,255,1)"),
        ("Cyan", p => p.Cyan, "rgba(41,209,240,1)"),
        ("Green", p => p.Green, "rgba(51,204,102,1)"),
        ("Red", p => p.Red, "rgba(255,74,66,1)"),
        ("Amber", p => p.Amber, "rgba(255,184,56,1)"),
        ("StageText", p => p.StageText, "rgba(255,255,255,0.95)"),
        ("StageSecondaryText", p => p.StageSecondaryText, "rgba(255,255,255,0.62)"),
        ("Primary", p => p.Primary, "rgba(255,255,255,0.85)"),
        ("Secondary", p => p.Secondary, "rgba(255,255,255,0.55)"),
        ("Tertiary", p => p.Tertiary, "rgba(255,255,255,0.25)"),
        ("Gray", p => p.Gray, "rgba(142,142,147,1)"),
        ("Glass", p => p.Glass, "rgba(255,255,255,0.1)"),
        ("Brand0", p => p.Brand[0], "rgba(130,110,255,1)"),
        ("Brand1", p => p.Brand[1], "rgba(41,209,240,1)"),
    ];

    static readonly (string Name, Func<Palette, Rgba> Get, string Css)[] LightExpected =
    [
        ("Stage", p => p.Stage, "rgba(241,243,248,1)"),
        ("Panel", p => p.Panel, "rgba(249,249,252,1)"),
        ("Card", p => p.Card, "rgba(255,255,255,0.88)"),
        ("CardHover", p => p.CardHover, "rgba(0,0,0,0.05)"),
        ("Input", p => p.Input, "rgba(0,0,0,0.045)"),
        ("Hairline", p => p.Hairline, "rgba(0,0,0,0.1)"),
        ("ControlFill", p => p.ControlFill, "rgba(0,0,0,0.065)"),
        ("Violet", p => p.Violet, "rgba(102,79,230,1)"),
        ("Cyan", p => p.Cyan, "rgba(10,148,184,1)"),
        ("Green", p => p.Green, "rgba(26,158,71,1)"),
        ("Red", p => p.Red, "rgba(214,43,41,1)"),
        ("Amber", p => p.Amber, "rgba(199,122,5,1)"),
        ("StageText", p => p.StageText, "rgba(0,0,0,0.88)"),
        ("StageSecondaryText", p => p.StageSecondaryText, "rgba(0,0,0,0.58)"),
        ("Primary", p => p.Primary, "rgba(0,0,0,0.85)"),
        ("Secondary", p => p.Secondary, "rgba(0,0,0,0.5)"),
        ("Tertiary", p => p.Tertiary, "rgba(0,0,0,0.26)"),
        ("Gray", p => p.Gray, "rgba(142,142,147,1)"),
        ("Glass", p => p.Glass, "rgba(255,255,255,0.55)"),
        ("Brand0", p => p.Brand[0], "rgba(102,79,230,1)"),
        ("Brand1", p => p.Brand[1], "rgba(10,148,184,1)"),
    ];

    // describe: tokens
    [Fact(DisplayName = "has the spacing and radius steps of the Swift DesignTokens")]
    public void TokenSteps()
    {
        Assert.Equal([4.0, 6, 8, 12, 16, 24],
            [Tokens.Spacing.Xxs, Tokens.Spacing.Xs, Tokens.Spacing.Sm, Tokens.Spacing.Md, Tokens.Spacing.Lg, Tokens.Spacing.Xl]);
        Assert.Equal([8.0, 12, 14], [Tokens.Radius.Sm, Tokens.Radius.Md, Tokens.Radius.Lg]);
        Assert.Equal(40, Tokens.TitleBarInset);
        Assert.Equal([272.0, 288, 440, 1],
            [Tokens.Layout.SidebarWidth, Tokens.Layout.InspectorWidth, Tokens.Layout.StageMinWidth, Tokens.Layout.Hairline]);
    }

    [Fact(DisplayName = "has the typography table of the Swift DesignTokens")]
    public void TypographyTable()
    {
        Assert.Equal(new Tokens.FontSpec(17, Tokens.Weight.Bold, Rounded: true), Tokens.Typography.Title);
        Assert.Equal(new Tokens.FontSpec(13, Tokens.Weight.Bold), Tokens.Typography.Headline);
        Assert.Equal(new Tokens.FontSpec(11), Tokens.Typography.Subheadline);
        Assert.Equal(new Tokens.FontSpec(13), Tokens.Typography.Body);
        Assert.Equal(new Tokens.FontSpec(10), Tokens.Typography.Caption);
        Assert.Equal(new Tokens.FontSpec(13, Digits: true), Tokens.Typography.MonoDigit);
    }

    // describe: palette
    [Fact(DisplayName = "turns the dark Swift values into 8-bit rgba")]
    public void DarkRgba()
    {
        var p = Palettes.Dark;
        Assert.Equal("rgba(9,10,17,1)", p.Stage.ToCss());
        Assert.Equal("rgba(18,19,27,1)", p.Panel.ToCss());
        Assert.Equal("rgba(255,255,255,0.09)", p.Hairline.ToCss());
        Assert.Equal("rgba(0,0,0,0.28)", p.Input.ToCss());
        Assert.Equal("rgba(130,110,255,1)", p.Violet.ToCss());
    }

    [Fact(DisplayName = "turns the light Swift values into 8-bit rgba")]
    public void LightRgba()
    {
        var p = Palettes.Light;
        Assert.Equal("rgba(241,243,248,1)", p.Stage.ToCss());
        Assert.Equal("rgba(214,43,41,1)", p.Red.ToCss());
        Assert.Equal("rgba(255,255,255,0.88)", p.Card.ToCss());
    }

    [Fact(DisplayName = "gives the stage text of each scheme as the Swift extension does")]
    public void StageText()
    {
        Assert.Equal("rgba(255,255,255,0.95)", Palettes.Dark.StageText.ToCss());
        Assert.Equal("rgba(0,0,0,0.58)", Palettes.Light.StageSecondaryText.ToCss());
    }

    [Fact(DisplayName = "every dark palette member equals what the TS computes")]
    public void EveryDarkMember()
    {
        foreach (var (name, get, css) in DarkExpected)
            Assert.True(css == get(Palettes.Dark).ToCss(), name);
    }

    [Fact(DisplayName = "every light palette member equals what the TS computes")]
    public void EveryLightMember()
    {
        foreach (var (name, get, css) in LightExpected)
            Assert.True(css == get(Palettes.Light).ToCss(), name);
    }

    [Fact(DisplayName = "selects the palette by theme mode and scheme")]
    public void ForMode()
    {
        Assert.Equal(ThemeMode.Dark, Palettes.For(ThemeMode.Dark).Scheme);
        Assert.Equal(ThemeMode.Light, Palettes.For(ThemeMode.Light).Scheme);
        Assert.Equal(Palettes.Light.Stage, Palettes.For(ThemeMode.Light).Stage);
    }

    [Fact(DisplayName = "withOpacity multiplies the alpha and rounds to three decimals")]
    public void WithOpacity()
    {
        Assert.Equal("rgba(0,0,0,0.14)", Palettes.Dark.Input.WithOpacity(0.5).ToCss());
        Assert.Equal("rgba(255,255,255,0.048)", Palettes.Dark.Card.WithOpacity(0.875).ToCss()); // 0.055*0.875=0.048125
        Assert.Equal("rgba(130,110,255,0.333)", Palettes.Dark.Violet.WithOpacity(1.0 / 3).ToCss());
    }
}
