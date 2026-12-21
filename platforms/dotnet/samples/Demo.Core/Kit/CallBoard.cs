namespace Demo.Core.Kit;

/// <summary>One account's call, as the call list shows it. Id is the account key (user@domain).</summary>
public sealed record CallRow(
    string Id,
    string AccountLabel,
    string Peer,
    Direction Direction,
    CallPhase Phase,
    CallMode Mode,
    bool RemoteHeld,
    bool Video,
    DateTimeOffset? AnsweredAt);

/// <summary>The calls of all accounts, one row per account with a call, in first-seen order.</summary>
public sealed class CallBoard
{
    private readonly List<CallRow> list = [];

    public IReadOnlyList<CallRow> Rows => list;

    /// <summary>Sets the row of an account; null removes it.</summary>
    public void Set(CallRow? row, string key)
    {
        var index = list.FindIndex(r => r.Id == key);
        if (row is not null && index >= 0) list[index] = row;
        else if (row is not null) list.Add(row);
        else if (index >= 0) list.RemoveAt(index);
    }

    /// <summary>The private row, else the first merged one, else the first.</summary>
    public CallRow? Focus =>
        list.Find(r => r.Mode == CallMode.Private) ?? list.Find(r => r.Mode == CallMode.Merged) ?? (list.Count > 0 ? list[0] : null);

    public IReadOnlyList<CallAction> Actions(string key)
    {
        var row = list.Find(r => r.Id == key);
        if (row is null) return [];
        switch (row.Phase)
        {
            case CallPhase.Incoming:
                return [CallAction.Answer, CallAction.Decline];
            case CallPhase.Dialing:
            case CallPhase.RingingOut:
                return [CallAction.HangUp];
            default:
                return row.Mode switch
                {
                    CallMode.Private => [CallAction.Hold, CallAction.HangUp],
                    CallMode.Held => [CallAction.Resume, CallAction.HangUp],
                    CallMode.Merged => [CallAction.Split, CallAction.HangUp],
                    _ => [CallAction.HangUp],
                };
        }
    }

    /// <summary>The active calls, when there are at least two.</summary>
    public IReadOnlyList<string> Mergeable
    {
        get
        {
            var active = list.Where(r => r.Phase == CallPhase.Active).ToList();
            return active.Count >= 2 ? active.Select(r => r.Id).ToList() : [];
        }
    }

    public bool CanMerge
    {
        get
        {
            var keys = new HashSet<string>(Mergeable);
            return keys.Count > 0 && !list.Where(r => keys.Contains(r.Id)).All(r => r.Mode == CallMode.Merged);
        }
    }
}
