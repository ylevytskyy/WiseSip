using Demo.Core.Kit;

namespace Demo.Core.Model;

/// <summary>The launch of the real phone from command-line tokens (port of parseNativeLaunch in native.ts).</summary>
public static partial class NativeLaunch
{
    private static bool IsOn(string? v) => v is "1" or "true";

    /// <summary>
    /// Tokens key=value or --key=value: accounts= and script= as ParseLaunchQuery reads them, then server, port, transport,
    /// synthetic, silent, auto-register and auto-answer. The first occurrence of a key wins; anything unknown or malformed is ignored.
    /// </summary>
    public static LaunchOptions Parse(IReadOnlyList<string> args)
    {
        var query = new Dictionary<string, string>(StringComparer.Ordinal);
        foreach (var arg in args)
        {
            var pair = arg.StartsWith("--", StringComparison.Ordinal) ? arg[2..] : arg;
            var eq = pair.IndexOf('=', StringComparison.Ordinal);
            if (eq <= 0) continue;
            query.TryAdd(pair[..eq], Launch.Decode(pair[(eq + 1)..]));
        }
        string? Get(string name) => query.GetValueOrDefault(name);

        var o = Launch.ParseLaunchQuery(
            "?accounts=" + Uri.EscapeDataString(Get("accounts") ?? "").Replace("%3A", ":", StringComparison.OrdinalIgnoreCase).Replace("%2C", ",", StringComparison.OrdinalIgnoreCase)
            + "&script=" + Uri.EscapeDataString(Get("script") ?? ""));
        var server = Get("server");
        if (!string.IsNullOrEmpty(server)) o.Server = server;
        var port = Get("port");
        if (port is not null && PortPattern().IsMatch(port) && port.Length <= 5 && int.Parse(port, System.Globalization.CultureInfo.InvariantCulture) <= 65535)
            o.Port = int.Parse(port, System.Globalization.CultureInfo.InvariantCulture);
        switch (Get("transport")?.ToLowerInvariant())
        {
            case "udp": o.Tcp = false; break;
            case "tcp": o.Tcp = true; break;
        }
        o.Synthetic = IsOn(Get("synthetic"));
        o.Silent = IsOn(Get("silent"));
        o.AutoRegister = IsOn(Get("auto-register"));
        o.AutoAnswer = IsOn(Get("auto-answer"));
        return o;
    }

    [System.Text.RegularExpressions.GeneratedRegex(@"^[0-9]+\z")]
    private static partial System.Text.RegularExpressions.Regex PortPattern();
}
