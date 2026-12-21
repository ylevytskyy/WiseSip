namespace Demo.Core.View.Layout;

/// <summary>The room the system takes at each edge of the window: status bar and notch, home indicator, rounded corners, landscape sides.</summary>
public sealed record Insets(double Top, double Right, double Bottom, double Left)
{
    public static readonly Insets None = new(0, 0, 0, 0);

    /// <summary>The web has no notch: <c>?insets=47,0,34,0</c> (top, right, bottom, left) draws the window as a phone with one would.</summary>
    public static Insets? ParseInsets(string search)
    {
        var raw = new UrlSearchParams(search).Get("insets");
        if (raw is null) return null;
        var parts = raw.Split(',');
        if (parts.Length != 4 || !parts.All(IsNumber)) return null;
        var n = parts.Select(p => double.Parse(p, System.Globalization.CultureInfo.InvariantCulture)).ToArray();
        return new Insets(n[0], n[1], n[2], n[3]);
    }

    // The TS regex /^\d+(\.\d+)?$/: ASCII digits, optionally one fraction; no sign, no space, no newline.
    private static bool IsNumber(string p)
    {
        var dot = p.IndexOf('.');
        var whole = dot < 0 ? p : p[..dot];
        var fraction = dot < 0 ? null : p[(dot + 1)..];
        return IsDigits(whole) && (fraction is null || IsDigits(fraction));
    }

    private static bool IsDigits(string s) => s.Length > 0 && s.All(c => c is >= '0' and <= '9');

    /// <summary>Where a panel of the narrow layout starts: under the two top buttons (14 margin, 28 high, 8 gap) and the status bar.</summary>
    public static double PanelTop(Insets insets) => insets.Top + 14 + 28 + 8;
}
