using System.Globalization;
using System.Text;
using System.Text.RegularExpressions;

namespace Demo.Core.Kit;

/// <summary>One step of --script (or script= in the address). Port of kit/launch.ts.</summary>
public abstract record ScriptStep
{
    public sealed record Wait(double Seconds) : ScriptStep;
    public sealed record Call(string Target, bool Video) : ScriptStep;
    public sealed record Answer(bool Video) : ScriptStep;
    public sealed record Decline : ScriptStep;
    public sealed record Hold : ScriptStep;
    public sealed record Resume : ScriptStep;
    public sealed record Mute(bool On) : ScriptStep;
    public sealed record Camera(bool On) : ScriptStep;
    public sealed record Digits(string Value) : ScriptStep;
    public sealed record HangUp : ScriptStep;
    public sealed record CallFrom(string User, string Target, bool Video) : ScriptStep;
    public sealed record AnswerAccount(string User) : ScriptStep;
    public sealed record HoldAccount(string User) : ScriptStep;
    public sealed record ResumeAccount(string User) : ScriptStep;
    public sealed record HangUpAccount(string User) : ScriptStep;
    public sealed record Merge : ScriptStep;
    public sealed record Split(string User) : ScriptStep;
    public sealed record WaitCalls(int Count) : ScriptStep;
    public sealed record Screenshot : ScriptStep;
}

public sealed record LaunchAccount(string User, string Password)
{
    private bool PrintMembers(System.Text.StringBuilder b)
    {
        b.Append($"User = {User}, Password = ***");
        return true;
    }
}

public sealed class LaunchOptions
{
    public string? User { get; set; }
    public string? Password { get; set; }
    public string? Server { get; set; }
    public int? Port { get; set; }
    /// <summary>null: not given; false: UDP; true: TCP.</summary>
    public bool? Tcp { get; set; }
    public bool Synthetic { get; set; }
    public bool Silent { get; set; }
    public bool AutoRegister { get; set; }
    public bool AutoAnswer { get; set; }
    public string? AutoCall { get; set; }
    public List<ScriptStep> Script { get; set; } = [];
    public string? LogFile { get; set; }
    public string? SnapshotFile { get; set; }
    public double? WindowX { get; set; }
    public double? WindowY { get; set; }
    public List<LaunchAccount> ExtraAccounts { get; set; } = [];
    public string? WindowPNG { get; set; }

    /// <summary>Any of the five account flags, or an extra account: the accounts live in an ephemeral store.</summary>
    public bool IsEphemeral =>
        User is not null || Password is not null || Server is not null ||
        Port is not null || Tcp is not null || ExtraAccounts.Count > 0;

    /// <summary>--user/--password first (when a user is given), then the extra accounts.</summary>
    public IReadOnlyList<LaunchAccount> CliAccounts
    {
        get
        {
            var all = new List<LaunchAccount>();
            if (!string.IsNullOrEmpty(User)) all.Add(new LaunchAccount(User, Password ?? ""));
            all.AddRange(ExtraAccounts);
            return all;
        }
    }
}

public static partial class Launch
{
    [GeneratedRegex(@"^[+-]?([0-9]+\.?[0-9]*|\.[0-9]+)([eE][+-]?[0-9]+)?\z", RegexOptions.CultureInvariant)]
    private static partial Regex DecimalRe();

    [GeneratedRegex(@"^[+-]?[0-9]+\z", RegexOptions.CultureInvariant)]
    private static partial Regex IntegerRe();

    /// <summary>Swift Double(text), decimal forms only; null when it is not a finite number.</summary>
    private static double? ToDouble(string text)
    {
        if (!DecimalRe().IsMatch(text)) return null;
        var n = double.Parse(text, NumberStyles.Float, CultureInfo.InvariantCulture);
        return double.IsFinite(n) ? n : null;
    }

    /// <summary>Swift UInt16(text).</summary>
    private static int? ToUInt16(string text)
    {
        if (!IntegerRe().IsMatch(text)) return null;
        var n = double.Parse(text, NumberStyles.Float, CultureInfo.InvariantCulture);
        return n >= 0 && n <= 65535 ? (int)n : null;
    }

    /// <summary>Swift split(separator:, maxSplits: 1), which leaves out empty pieces.</summary>
    private static List<string> SplitOnceOmittingEmpty(string text, string separator)
    {
        var at = text.IndexOf(separator, StringComparison.Ordinal);
        var pieces = at < 0 ? [text] : new List<string> { text[..at], text[(at + separator.Length)..] };
        return pieces.Where(p => p.Length > 0).ToList();
    }

    /// <summary>Swift split(separator:, maxSplits: 1, omittingEmptySubsequences: false).</summary>
    private static string[] SplitOnce(string text, string separator)
    {
        var at = text.IndexOf(separator, StringComparison.Ordinal);
        return at < 0 ? [text] : [text[..at], text[(at + separator.Length)..]];
    }

    public static LaunchOptions DefaultLaunchOptions() => new();

    /// <summary>wait=2, call=1003, ...; per account call-from=1171:1173, answer=&lt;user&gt;, ...; null for anything else.</summary>
    public static ScriptStep? ParseScriptStep(string text)
    {
        var parts = SplitOnceOmittingEmpty(text, "=");
        var name = parts.Count > 0 ? parts[0] : "";
        var value = parts.Count == 2 && parts[1].Length > 0 ? parts[1] : null;
        if (value is not null)
        {
            switch (name)
            {
                case "wait":
                {
                    var seconds = ToDouble(value);
                    return seconds is >= 0 and <= 3600 ? new ScriptStep.Wait(seconds.Value) : null;
                }
                case "call-from":
                case "call-audio-from":
                {
                    var pair = SplitOnce(value, ":");
                    if (pair.Length != 2 || pair[0].Length == 0 || pair[1].Length == 0) return null;
                    return new ScriptStep.CallFrom(pair[0], pair[1], name == "call-from");
                }
                case "answer": return new ScriptStep.AnswerAccount(value);
                case "hold": return new ScriptStep.HoldAccount(value);
                case "resume": return new ScriptStep.ResumeAccount(value);
                case "hang-up": return new ScriptStep.HangUpAccount(value);
                case "split": return new ScriptStep.Split(value);
                case "wait-calls":
                {
                    if (!IntegerRe().IsMatch(value)) return null;
                    var n = double.Parse(value, NumberStyles.Float, CultureInfo.InvariantCulture);
                    return n >= 1 && n <= 8 ? new ScriptStep.WaitCalls((int)n) : null;
                }
                case "call": return new ScriptStep.Call(value, true);
                case "call-audio": return new ScriptStep.Call(value, false);
                case "digits": return new ScriptStep.Digits(value);
                default: return null;
            }
        }
        return name switch
        {
            "merge" => new ScriptStep.Merge(),
            "screenshot" => new ScriptStep.Screenshot(),
            "answer" => new ScriptStep.Answer(true),
            "answer-audio" => new ScriptStep.Answer(false),
            "decline" => new ScriptStep.Decline(),
            "hold" => new ScriptStep.Hold(),
            "resume" => new ScriptStep.Resume(),
            "mute" => new ScriptStep.Mute(true),
            "unmute" => new ScriptStep.Mute(false),
            "camera-off" => new ScriptStep.Camera(false),
            "camera-on" => new ScriptStep.Camera(true),
            "hang-up" => new ScriptStep.HangUp(),
            _ => null,
        };
    }

    public static IReadOnlyList<ScriptStep> ParseScript(string text)
    {
        var steps = new List<ScriptStep>();
        foreach (var piece in text.Split(','))
        {
            if (piece.Length == 0) continue;
            var step = ParseScriptStep(piece);
            if (step is not null) steps.Add(step);
        }
        return steps;
    }

    /// <summary>args excludes the program name.</summary>
    public static LaunchOptions ParseLaunchArgs(IReadOnlyList<string> args)
    {
        var o = DefaultLaunchOptions();
        var i = 0;
        string? Value()
        {
            if (i + 1 >= args.Count) return null;
            i += 1;
            return args[i];
        }
        double? Num(string? v, Func<string, double?> f) => v is null ? null : f(v);
        while (i < args.Count)
        {
            switch (args[i])
            {
                case "--user": o.User = Value(); break;
                case "--password": o.Password = Value(); break;
                case "--server": o.Server = Value(); break;
                case "--port": o.Port = (int?)Num(Value(), t => ToUInt16(t)); break;
                case "--transport":
                {
                    var t = Value()?.ToLowerInvariant();
                    if (t == "udp") o.Tcp = false;
                    else if (t == "tcp") o.Tcp = true;
                    break;
                }
                case "--synthetic": o.Synthetic = true; break;
                case "--silent": o.Silent = true; break;
                case "--auto-register": o.AutoRegister = true; break;
                case "--auto-answer": o.AutoAnswer = true; break;
                case "--auto-call": o.AutoCall = Value(); break;
                case "--script": o.Script = ParseScript(Value() ?? "").ToList(); break;
                case "--account":
                {
                    var v = Value();
                    if (v is not null)
                    {
                        var pair = SplitOnce(v, ":");
                        if (pair.Length == 2 && pair[0].Length > 0 && pair[1].Length > 0)
                            o.ExtraAccounts.Add(new LaunchAccount(pair[0], pair[1]));
                    }
                    break;
                }
                case "--window-png": o.WindowPNG = Value(); break;
                case "--log": o.LogFile = Value(); break;
                case "--snapshot": o.SnapshotFile = Value(); break;
                case "--window-x": o.WindowX = Num(Value(), ToDouble); break;
                case "--window-y": o.WindowY = Num(Value(), ToDouble); break;
                default: break;
            }
            i += 1;
        }
        return o;
    }

    private static int HexVal(char c) => c switch
    {
        >= '0' and <= '9' => c - '0',
        >= 'a' and <= 'f' => c - 'a' + 10,
        >= 'A' and <= 'F' => c - 'A' + 10,
        _ => -1,
    };

    /// <summary>JS decodeURIComponent; any malformed escape or invalid UTF-8 gives the input back unchanged. '+' stays '+'.</summary>
    internal static string Decode(string text)
    {
        if (!text.Contains('%')) return text;
        var strict = new UTF8Encoding(false, true);
        var sb = new StringBuilder();
        var bytes = new List<byte>();
        try
        {
            var i = 0;
            while (i < text.Length)
            {
                if (text[i] == '%')
                {
                    if (i + 2 >= text.Length) return text;
                    var h = HexVal(text[i + 1]);
                    var l = HexVal(text[i + 2]);
                    if (h < 0 || l < 0) return text;
                    bytes.Add((byte)(h * 16 + l));
                    i += 3;
                }
                else
                {
                    if (bytes.Count > 0) { sb.Append(strict.GetString(bytes.ToArray())); bytes.Clear(); }
                    sb.Append(text[i]);
                    i += 1;
                }
            }
            if (bytes.Count > 0) sb.Append(strict.GetString(bytes.ToArray()));
        }
        catch (DecoderFallbackException)
        {
            return text;
        }
        return sb.ToString();
    }

    /// <summary>The launch of the web build: ?script=call=1003,wait=4&amp;accounts=1001,1002:pw.</summary>
    public static LaunchOptions ParseLaunchQuery(string url)
    {
        var noFragment = url.Split('#')[0];
        var at = noFragment.IndexOf('?');
        var query = at >= 0 ? noFragment[(at + 1)..] : noFragment.StartsWith("http", StringComparison.Ordinal) ? "" : noFragment;
        var ps = new Dictionary<string, string>(StringComparer.Ordinal);
        foreach (var pair in query.Split('&'))
        {
            if (pair.Length == 0) continue;
            var eq = pair.IndexOf('=');
            var key = Decode(eq < 0 ? pair : pair[..eq]);
            if (!ps.ContainsKey(key)) ps[key] = Decode(eq < 0 ? "" : pair[(eq + 1)..]);
        }
        var o = DefaultLaunchOptions();
        o.Script = ParseScript(ps.GetValueOrDefault("script", "")).ToList();
        foreach (var item in ps.GetValueOrDefault("accounts", "").Split(','))
        {
            var pair = SplitOnce(item, ":");
            var rawPassword = pair.Length > 1 ? pair[1] : "";
            var user = Decode(pair[0]);
            if (user.Length > 0) o.ExtraAccounts.Add(new LaunchAccount(user, Decode(rawPassword)));
        }
        return o;
    }
}
