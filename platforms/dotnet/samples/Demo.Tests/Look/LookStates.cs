namespace Demo.Tests.Look;

/// <summary>
/// The twelve look states and the launch of each, copied from platforms/expo/verify/e2e/compare.ts (launches, CLOCK, openState)
/// and e2e/dotnet-references.spec.ts (theme and language of idle-light, idle-uk, accounts-editor-uk). Every picture is captured flat.
/// </summary>
public static class LookStates
{
    /// <summary>The frozen clock of every look state: 2026-01-01 07:05:13 local time.</summary>
    public const string Clock = "2026-01-01T07:05:13";
    private const string One = "1001:test1001";
    private const string Second = One + ",1003:test1003";
    public const string EditorProfiles = "Alice (1171):1171:test1171:on,Bob (1172):1172:test1172:on,Spare (1173):1173:test1173:off";

    private static string Call(string dial) => $"wait=3,{dial}=1003,wait-calls=1,wait=4";

    private sealed record Launch(string? Accounts, string Script, string? Profiles = null, bool Editor = false, int? Preview = null, string? Incoming = null);

    private static readonly Dictionary<string, Launch> Launches = new()
    {
        ["accounts-editor-en"] = new(null, "wait=4", EditorProfiles, true),
        ["accounts-editor-uk"] = new(null, "wait=4", EditorProfiles, true),
        ["idle"] = new(One, "wait=3"),
        ["idle-light"] = new(One, "wait=3"),
        ["idle-uk"] = new(One, "wait=3"),
        ["audio-call"] = new(One, Call("call-audio")),
        ["video-call"] = new(One, Call("call")),
        ["hold"] = new(One, Call("call") + ",hold,wait=2"),
        ["incoming"] = new(One, "wait=8", Incoming: "1003:6"),
        ["accounts-main"] = new(Second, "wait=4"),
        ["two-calls"] = new(One, "wait=3", Preview: 2),
        ["merged"] = new(One, "wait=3", Preview: 4),
    };

    public static IReadOnlyList<string> Names { get; } = Launches.Keys.ToList();

    public static string Theme(string name) => name == "idle-light" ? "light" : "dark";

    public static string Lang(string name) => name.EndsWith("uk", StringComparison.Ordinal) ? "uk" : "en";

    /// <summary>The command-line tokens of the state (key=value), flat, with its theme and language.</summary>
    public static IReadOnlyList<string> Args(string name)
    {
        if (!Launches.TryGetValue(name, out var l)) throw new ArgumentException("no launch for the state " + name);
        var args = new List<string> { "script=" + l.Script, "clock=" + Clock };
        if (l.Accounts is not null) args.Add("accounts=" + l.Accounts);
        if (l.Profiles is not null) args.Add("profiles=" + l.Profiles);
        if (l.Editor) args.Add("editor=1");
        if (l.Preview is { } p) args.Add("preview=" + p);
        if (l.Incoming is not null) args.Add("incoming=" + l.Incoming);
        args.Add("theme=" + Theme(name));
        args.Add("lang=" + Lang(name));
        args.Add("capture=flat");
        return args;
    }
}
