using System.Globalization;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using Demo.Core.Design;
using Demo.Core.View.Inspector;
using Demo.Design;

namespace Demo.Inspector;

/// <summary>One figure with the last minute of it drawn underneath (Sparkline.tsx SparkTile, Swift SparkTile).</summary>
public class SparkTile : Card
{
    private readonly AppText _title = new() { Size = 10, Weight = Tokens.Weight.Medium, Tone = AppTextTone.Secondary, Lines = 1 };
    private readonly AppText _value = new() { Size = 17, Weight = Tokens.Weight.Semibold, Rounded = true, Digits = true, Lines = 1, Tracking = 0.33 };
    private readonly AppText _unit = new() { Size = 9.5, Weight = Tokens.Weight.Medium, Tone = AppTextTone.Secondary, Lines = 1 };
    private readonly SparkChart _chart = new() { Margin = new Thickness(0) };

    public SparkTile()
    {
        // The TS rows sit at half pixels (0.5 above the figure and above the chart); the browser rounds them to 1 and 1, Avalonia to 0 and 1.
        Padding = new Thickness(9, 7, 9, 5);
        _title.LineHeight = 12;
        _value.LineHeight = 20;
        AutomationProperties.SetAutomationId(_chart, "spark");
        // Baseline alignment of the TS row: the 20 high figure has its baseline 16 down, the unit (11 high) 9 down.
        _unit.Margin = new Thickness(0, 7, 0, 0);
        var row = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 3, Margin = new Thickness(0, 1, 0, 0), Children = { _value, _unit } };
        Child = new StackPanel { Spacing = 2, Children = { _title, row, _chart } };
    }

    public void Update(string title, string value, string unit, string tint, params IReadOnlyList<ChartPoint>[] series)
    {
        _title.Text = title;
        _value.Text = value;
        _unit.Text = unit;
        _chart.Tint = tint;
        _chart.Series = series;
    }
}

/// <summary>JS number.toFixed for the figures of the tiles.</summary>
internal static class Figure
{
    public static string Fixed(double value, int digits) => value.ToString("F" + digits, CultureInfo.InvariantCulture);
}
