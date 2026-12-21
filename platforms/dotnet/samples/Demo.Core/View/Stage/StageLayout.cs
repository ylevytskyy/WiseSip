namespace Demo.Core.View.Stage;

/// <summary>How tall the centre can afford its hero to be: full avatar, a small one, or text only.</summary>
public enum HeroSize { Full, Compact, Text }

public static class StageLayout
{
    /// <summary>The hero for a centre height: 380+ draws the big avatar, 200+ a small one, under that only the lines.</summary>
    public static HeroSize HeroSizeFor(double availableHeight) =>
        availableHeight >= 380 ? HeroSize.Full : availableHeight >= 200 ? HeroSize.Compact : HeroSize.Text;

    /// <summary>Whether the call list is drawn: never with no calls; on a phone only from two calls (the pill and the hero carry one).</summary>
    public static bool ShowsCallList(bool narrow, int rows) => rows > 0 && (!narrow || rows >= 2);
}
