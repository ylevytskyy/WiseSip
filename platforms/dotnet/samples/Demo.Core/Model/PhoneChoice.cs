namespace Demo.Core.Model;

public enum PhoneKind { Simulated, Real }

/// <summary>
/// Simulated or real phone, decided from the command-line tokens: simulated when a token is "simulated" or
/// "simulated=1|true", or its key is a web-only one (clock, preview, profiles, incoming, editor); real otherwise,
/// so script= alone is real (the real call stage runs a script).
/// </summary>
public static class PhoneChoice
{
    private static readonly HashSet<string> WebOnlyKeys = new(StringComparer.Ordinal) { "clock", "preview", "profiles", "incoming", "editor" };

    public static PhoneKind For(IReadOnlyList<string> args)
    {
        foreach (var arg in args)
        {
            var token = arg.StartsWith("--", StringComparison.Ordinal) ? arg[2..] : arg;
            var eq = token.IndexOf('=', StringComparison.Ordinal);
            var key = eq < 0 ? token : token[..eq];
            var value = eq < 0 ? null : token[(eq + 1)..];
            if (key == "simulated" && (value is null or "1" or "true")) return PhoneKind.Simulated;
            if (WebOnlyKeys.Contains(key)) return PhoneKind.Simulated;
        }
        return PhoneKind.Real;
    }
}
