namespace Demo.Core;

public enum Direction { Outgoing, Incoming }

public enum LogKind { Info, Registration, Call, Hold, Warning, Error }

public enum Transport { Udp, Tcp }

public enum CallPhase { Dialing, RingingOut, Incoming, Active }

/// <summary>Also the TS phone `Mode`.</summary>
public enum CallMode { Idle, Held, Private, Merged }

public enum CallAction { Answer, Decline, Hold, Resume, Split, HangUp }

public static class EnumNames
{
    /// <summary>The member name with the first letter lowercased ("RingingOut" -> "ringingOut").</summary>
    public static string TsName<T>(this T value) where T : struct, Enum
    {
        var name = value.ToString();
        return string.Concat(char.ToLowerInvariant(name[0]).ToString(), name.AsSpan(1));
    }
}
