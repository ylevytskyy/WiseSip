using System.Globalization;
using System.Text;
using System.Text.RegularExpressions;

namespace Demo.Core.Kit;

/// <summary>Ported from the Swift CallClock (Peer.swift).</summary>
public static class CallClock
{
    /// <summary>m:ss, or h:mm:ss from one hour on.</summary>
    public static string Format(double seconds)
    {
        var total = (long)Math.Truncate(Math.Max(0, seconds));
        var h = total / 3600;
        var m = total % 3600 / 60;
        var s = total % 60;
        var ss = s < 10 ? "0" + s.ToString(CultureInfo.InvariantCulture) : s.ToString(CultureInfo.InvariantCulture);
        if (h == 0) return m.ToString(CultureInfo.InvariantCulture) + ":" + ss;
        var mm = m < 10 ? "0" + m.ToString(CultureInfo.InvariantCulture) : m.ToString(CultureInfo.InvariantCulture);
        return h.ToString(CultureInfo.InvariantCulture) + ":" + mm + ":" + ss;
    }
}

/// <summary>The far end of a call as the UI names it; ported from the Swift Peer (WiseSipDemoKit/Peer.swift).</summary>
public sealed class Peer
{
    private static readonly Regex NonWord = new(@"[^\p{L}\p{N}]+", RegexOptions.CultureInvariant);

    public Peer(string raw)
    {
        var text = AccountProfiles.JsTrim(raw);
        var display = "";
        var uri = text;
        var open = text.IndexOf('<', StringComparison.Ordinal);
        if (open >= 0)
        {
            display = AccountProfiles.JsTrim(text[..open]).Trim('"');
            var rest = text[(open + 1)..];
            var close = rest.IndexOf('>', StringComparison.Ordinal);
            uri = close >= 0 ? rest[..close] : rest;
        }
        foreach (var scheme in new[] { "sips:", "sip:", "tel:" })
        {
            if (uri.ToLowerInvariant().StartsWith(scheme, StringComparison.Ordinal))
            {
                uri = uri[scheme.Length..];
                break;
            }
        }
        var cut = uri.IndexOfAny([';', '?']);
        if (cut >= 0) uri = uri[..cut];
        var user = "";
        var host = uri;
        var at = uri.LastIndexOf('@');
        if (at >= 0)
        {
            user = uri[..at];
            host = uri[(at + 1)..];
        }
        if (host.StartsWith('[') && host.Contains(']', StringComparison.Ordinal))
        {
            host = host[..(host.IndexOf(']', StringComparison.Ordinal) + 1)];
        }
        else
        {
            var colon = host.LastIndexOf(':');
            if (colon >= 0 && host.IndexOf(':', StringComparison.Ordinal) == colon) host = host[..colon];
        }
        Address = user == "" ? host : user + "@" + host;
        Name = display != "" ? display : user != "" ? user : host != "" ? host : "Unknown";
    }

    public string Name { get; }
    public string Address { get; }

    /// <summary>Up to two letters for an avatar; empty when the name has no letters (a number).</summary>
    public string Initials
    {
        get
        {
            var letters = new StringBuilder();
            var count = 0;
            foreach (var word in NonWord.Split(Name))
            {
                if (word == "") continue;
                var first = word.EnumerateRunes().First();
                if (!Rune.IsLetter(first)) continue;
                letters.Append(first.ToString());
                if (++count == 2) break;
            }
            return letters.ToString().ToUpperInvariant();
        }
    }

    /// <summary>A colour for the avatar, the same on every run: 0 up to 1 (FNV-1a over the user part, as the Swift one).</summary>
    public double Hue
    {
        get
        {
            var user = Address.Split('@')[0];
            unchecked
            {
                var hash = 0xcbf29ce484222325UL;
                foreach (var b in Encoding.UTF8.GetBytes(user)) hash = (hash ^ b) * 0x00000100000001b3UL;
                hash = (hash ^ (hash >> 29)) * 0x9e3779b97f4a7c15UL;
                return (double)(hash >> 40) / (1 << 24);
            }
        }
    }
}
