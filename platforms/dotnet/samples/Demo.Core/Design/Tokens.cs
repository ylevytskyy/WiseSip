namespace Demo.Core.Design;

/// <summary>Spacing, corner radius and type tokens (design/tokens.ts). The font face is chosen in the Avalonia layer.</summary>
public static class Tokens
{
    public static class Spacing
    {
        public const double Xxs = 4, Xs = 6, Sm = 8, Md = 12, Lg = 16, Xl = 24;
    }

    public static class Radius
    {
        public const double Sm = 8, Md = 12, Lg = 14;
    }

    /// <summary>The room the traffic lights need above a panel's first row.</summary>
    public const double TitleBarInset = 40;

    public static class Layout
    {
        public const double SidebarWidth = 272, InspectorWidth = 288, StageMinWidth = 440, Hairline = 1;
    }

    public enum Weight { Regular = 400, Medium = 500, Semibold = 600, Bold = 700 }

    public readonly record struct FontSpec(
        double Size, Weight Weight = Weight.Regular, bool Rounded = false, bool Digits = false, bool Mono = false);

    public static class Typography
    {
        public static FontSpec Title { get; } = new(17, Weight.Bold, Rounded: true);
        public static FontSpec Headline { get; } = new(13, Weight.Bold);
        public static FontSpec Subheadline { get; } = new(11);
        public static FontSpec Body { get; } = new(13);
        public static FontSpec Caption { get; } = new(10);
        public static FontSpec MonoDigit { get; } = new(13, Digits: true);
    }
}
