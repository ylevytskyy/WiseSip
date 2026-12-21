using System.Globalization;
using System.Text.RegularExpressions;
using Demo.Core.Kit;
using Demo.Core.View;

namespace Demo.Core.Model;

public sealed record WebProfile(string Label, string User, string Password, bool On)
{
    private bool PrintMembers(System.Text.StringBuilder b)
    {
        b.Append($"Label = {Label}, User = {User}, Password = ***, On = {On}");
        return true;
    }
}

public sealed record WebIncoming(string User, double Seconds);

/// <summary>What the address asks for; keys are those of Launch.ParseLaunchQuery and these. Port of model/web.ts WebLaunch.</summary>
public sealed record WebLaunch(LaunchOptions Launch)
{
    /// <summary>clock=&lt;ISO time&gt;, in Unix ms.</summary>
    public double? ClockStart { get; init; }
    public int? Preview { get; init; }
    public IReadOnlyList<WebProfile>? Profiles { get; init; }
    public bool Editor { get; init; }
    public WebIncoming? Incoming { get; init; }
}

public static partial class Web
{
    public const string PbxServer = "127.0.0.1";
    public const int PbxPort = 5070;
    public const string FarEndHost = "172.20.0.2";

    [GeneratedRegex(@"^[+-]?([0-9]+\.?[0-9]*|\.[0-9]+)([eE][+-]?[0-9]+)?\z", RegexOptions.CultureInvariant)]
    private static partial Regex DecimalRe();

    [GeneratedRegex(@"^0[xX][0-9a-fA-F]+\z", RegexOptions.CultureInvariant)]
    private static partial Regex HexRe();

    [GeneratedRegex(@"^0[bB][01]+\z", RegexOptions.CultureInvariant)]
    private static partial Regex BinaryRe();

    [GeneratedRegex(@"^0[oO][0-7]+\z", RegexOptions.CultureInvariant)]
    private static partial Regex OctalRe();

    [GeneratedRegex(@"^([0-9]{4})-([0-9]{2})-([0-9]{2})(?:T([0-9]{2}):([0-9]{2})(?::([0-9]{2})(?:\.([0-9]+))?)?(Z|[+-][0-9]{2}:[0-9]{2})?)?\z", RegexOptions.CultureInvariant)]
    private static partial Regex IsoRe();

    /// <summary>JS Number(text) for a string: trimmed; '' is 0; decimal, Infinity, 0x/0b/0o forms; otherwise NaN.</summary>
    internal static double JsNumber(string? text)
    {
        if (text is null) return double.NaN;
        var t = AccountProfiles.JsTrim(text);
        if (t.Length == 0) return 0;
        if (DecimalRe().IsMatch(t)) return double.Parse(t, NumberStyles.Float, CultureInfo.InvariantCulture);
        switch (t)
        {
            case "Infinity": case "+Infinity": return double.PositiveInfinity;
            case "-Infinity": return double.NegativeInfinity;
        }
        if (HexRe().IsMatch(t)) return Radix(t[2..], 16);
        if (BinaryRe().IsMatch(t)) return Radix(t[2..], 2);
        if (OctalRe().IsMatch(t)) return Radix(t[2..], 8);
        return double.NaN;
    }

    private static double Radix(string digits, int radix)
    {
        double n = 0;
        foreach (var c in digits) n = n * radix + (c <= '9' ? c - '0' : (c | 0x20) - 'a' + 10);
        return n;
    }

    /// <summary>Date.parse for ISO-8601 only (NOT-1:1: JS accepts legacy formats too). Unix ms, or null when invalid.</summary>
    internal static double? ParseIsoDate(string text)
    {
        var m = IsoRe().Match(text);
        if (!m.Success) return null;
        int G(int i) => int.Parse(m.Groups[i].Value, CultureInfo.InvariantCulture);
        var year = G(1);
        var month = G(2);
        var day = G(3);
        if (year < 1 || month < 1 || month > 12 || day < 1 || day > DateTime.DaysInMonth(year, month)) return null;
        if (!m.Groups[4].Success)
            return new DateTimeOffset(year, month, day, 0, 0, 0, TimeSpan.Zero).ToUnixTimeMilliseconds();
        var hour = G(4);
        var minute = G(5);
        var second = m.Groups[6].Success ? G(6) : 0;
        if (hour > 23 || minute > 59 || second > 59) return null;
        var ms = 0;
        if (m.Groups[7].Success)
            ms = int.Parse(m.Groups[7].Value.PadRight(3, '0')[..3], CultureInfo.InvariantCulture);
        var zone = m.Groups[8];
        if (!zone.Success)
        {
            var local = new DateTime(year, month, day, hour, minute, second, DateTimeKind.Local);
            return new DateTimeOffset(local).ToUnixTimeMilliseconds() + ms;
        }
        TimeSpan offset = TimeSpan.Zero;
        if (zone.Value != "Z")
        {
            var oh = int.Parse(zone.Value.Substring(1, 2), CultureInfo.InvariantCulture);
            var om = int.Parse(zone.Value.Substring(4, 2), CultureInfo.InvariantCulture);
            if (oh > 23 || om > 59) return null;
            offset = new TimeSpan(oh, om, 0);
            if (zone.Value[0] == '-') offset = -offset;
        }
        return new DateTimeOffset(year, month, day, hour, minute, second, offset).ToUnixTimeMilliseconds() + ms;
    }

    public static WebLaunch ParseWebLaunch(string search)
    {
        var launch = Launch.ParseLaunchQuery(search);
        // Accounts in the address are of the test PBX, with the test pattern and tone, auto-registered.
        if (launch.ExtraAccounts.Count > 0)
        {
            launch.Server = PbxServer;
            launch.Port = PbxPort;
            launch.Synthetic = true;
            launch.Silent = true;
            launch.AutoRegister = true;
        }
        var p = new UrlSearchParams(search);
        double? clockStart = null;
        var clock = p.Get("clock");
        if (clock is not null) clockStart = ParseIsoDate(clock);
        int? preview = null;
        var pn = JsNumber(p.Get("preview"));
        if (pn is 2 or 3 or 4) preview = (int)pn;
        var profiles = new List<WebProfile>();
        foreach (var item in (p.Get("profiles") ?? "").Split(','))
        {
            var parts = item.Split(':');
            var user = parts.Length > 1 ? parts[1] : "";
            if (user.Length == 0) continue;
            profiles.Add(new WebProfile(parts[0], user, parts.Length > 2 ? parts[2] : "", (parts.Length > 3 ? parts[3] : "off") == "on"));
        }
        if (profiles.Count > 0)
        {
            // Not PBX: a server or port on the launch would make the session ephemeral.
            launch.Synthetic = true;
            launch.Silent = true;
        }
        WebIncoming? incoming = null;
        var inc = (p.Get("incoming") ?? "").Split(':');
        var incUser = inc[0];
        var incSeconds = inc.Length > 1 ? inc[1] : null;
        if (incUser.Length > 0 && incSeconds is { Length: > 0 } && double.IsFinite(JsNumber(incSeconds)))
            incoming = new WebIncoming(incUser, JsNumber(incSeconds));
        return new WebLaunch(launch)
        {
            ClockStart = clockStart,
            Preview = preview,
            Profiles = profiles.Count > 0 ? profiles : null,
            Editor = p.Get("editor") == "1",
            Incoming = incoming,
        };
    }
}
