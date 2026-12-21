namespace Demo.Core.View.Layout;

public enum Panel { Sidebar, Inspector }

public static class Breakpoint
{
    public const double WideMin = 1000;

    public static bool IsWide(double width) => width >= WideMin;

    public static Panel? TogglePanel(Panel? open, Panel which) => open == which ? null : which;

    public static Panel? PanelAfterResize(Panel? open, double from, double to) => IsWide(from) == IsWide(to) ? open : null;

    public static double PanelWidth(double window, double fixedWidth) => window <= 440 ? window : Math.Min(fixedWidth, window);
}
