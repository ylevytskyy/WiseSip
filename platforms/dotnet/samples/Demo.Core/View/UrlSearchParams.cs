using System.Text;

namespace Demo.Core.View;

/// <summary>Behaves as the browser's URLSearchParams for reading: optional leading '?', '&' separated,
/// first '=' splits, '+' is a space, lenient percent-decoding, first value of a key wins.</summary>
public sealed class UrlSearchParams
{
    private readonly List<(string Key, string Value)> _pairs = [];

    public UrlSearchParams(string search)
    {
        var text = search.StartsWith('?') ? search[1..] : search;
        foreach (var part in text.Split('&'))
        {
            if (part.Length == 0) continue;
            var eq = part.IndexOf('=');
            var key = eq < 0 ? part : part[..eq];
            var value = eq < 0 ? "" : part[(eq + 1)..];
            _pairs.Add((Decode(key), Decode(value)));
        }
    }

    public string? Get(string key)
    {
        foreach (var (k, v) in _pairs)
            if (string.Equals(k, key, StringComparison.Ordinal)) return v;
        return null;
    }

    private static int Hex(char c) => c switch
    {
        >= '0' and <= '9' => c - '0',
        >= 'a' and <= 'f' => c - 'a' + 10,
        >= 'A' and <= 'F' => c - 'A' + 10,
        _ => -1,
    };

    private static string Decode(string s)
    {
        var bytes = new List<byte>(s.Length);
        for (var i = 0; i < s.Length; i++)
        {
            var c = s[i];
            if (c == '+') bytes.Add((byte)' ');
            else if (c == '%' && i + 2 < s.Length && Hex(s[i + 1]) >= 0 && Hex(s[i + 2]) >= 0)
            {
                bytes.Add((byte)(Hex(s[i + 1]) * 16 + Hex(s[i + 2])));
                i += 2;
            }
            else
            {
                var len = char.IsHighSurrogate(c) && i + 1 < s.Length && char.IsLowSurrogate(s[i + 1]) ? 2 : 1;
                bytes.AddRange(Encoding.UTF8.GetBytes(s.Substring(i, len)));
                i += len - 1;
            }
        }
        return Encoding.UTF8.GetString(bytes.ToArray());
    }
}
