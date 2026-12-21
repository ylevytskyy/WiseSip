using System.Globalization;

namespace Demo.Core.Kit;

/// <summary>Ported from the Swift CallHistory.swift. Date and TimeInterval stay DateTimeOffset and seconds.</summary>
public abstract record Outcome
{
    private Outcome() { }

    public sealed record Answered(double Duration) : Outcome;

    /// <summary>The caller gave up before we answered.</summary>
    public sealed record Missed : Outcome;

    /// <summary>We refused the call.</summary>
    public sealed record Declined : Outcome;

    /// <summary>We gave up before the far end answered.</summary>
    public sealed record Cancelled : Outcome;

    public sealed record Failed(string Reason) : Outcome;
}

/// <summary>One finished call of this session. Peer is the dialled target or the caller's From value, as the Core gave it.</summary>
public sealed record CallRecord(int Id, string Peer, Direction Direction, bool Video, DateTimeOffset StartedAt, Outcome Outcome);

/// <summary>The call that runs now, for the UI's name, direction and clock.</summary>
public sealed class CurrentCall
{
    public required string Peer { get; set; }
    public required Direction Direction { get; set; }
    public required bool Video { get; set; }
    public required DateTimeOffset StartedAt { get; set; }
    public DateTimeOffset? AnsweredAt { get; set; }
}

/// <summary>The calls of this session, newest first, reduced from PhoneEvents. Nothing is stored.</summary>
public sealed class CallHistory
{
    private const int MaxRecords = 50;

    private List<CallRecord> _records = new();
    private int _nextId;
    private bool _gaveUp;

    public IReadOnlyList<CallRecord> Records => _records;

    public CurrentCall? Current { get; private set; }

    public int MissedCount => _records.Count(r => r.Outcome is Outcome.Missed);

    public void Apply(PhoneEvent e, DateTimeOffset now)
    {
        switch (e)
        {
            case PhoneEvent.Calling ev:
                Current = new CurrentCall { Peer = ev.Target, Direction = Direction.Outgoing, Video = ev.Video, StartedAt = now };
                _gaveUp = false;
                break;
            case PhoneEvent.Incoming ev:
                Current = new CurrentCall { Peer = ev.From, Direction = Direction.Incoming, Video = ev.Video, StartedAt = now };
                _gaveUp = false;
                break;
            case PhoneEvent.Answered ev:
                if (Current is { } c)
                {
                    c.Video = ev.Video;
                    c.AnsweredAt = now;
                }
                break;
            case PhoneEvent.Cancelled:
                Close(new Outcome.Missed(), now);
                break;
            case PhoneEvent.Failed ev:
                Close(
                    _gaveUp
                        ? new Outcome.Cancelled()
                        : new Outcome.Failed(ev.Status is { } s ? $"{ev.Reason} ({s.ToString(CultureInfo.InvariantCulture)})" : ev.Reason),
                    now);
                break;
            case PhoneEvent.Ended:
            case PhoneEvent.Stopped:
                Close(null, now);
                break;
        }
    }

    /// <summary>We declined the call that rings; the Core says nothing more of it.</summary>
    public void Declined()
    {
        var c = Current;
        if (c is null || c.Direction != Direction.Incoming || c.AnsweredAt is not null) return;
        Close(new Outcome.Declined(), c.StartedAt);
    }

    /// <summary>We asked to hang up; if the call was still ringing out, its failure is our own cancel.</summary>
    public void HangUpRequested()
    {
        var c = Current;
        if (c is not null && c.Direction == Direction.Outgoing && c.AnsweredAt is null) _gaveUp = true;
    }

    /// <summary>
    /// Takes in records of another history (newest first, as Records holds them): each gets an id of this
    /// history, so records of several accounts can be listed together; the newest of them comes first.
    /// </summary>
    public void Merge(IReadOnlyList<CallRecord> others)
    {
        for (var i = others.Count - 1; i >= 0; i--)
        {
            _records.Insert(0, others[i] with { Id = _nextId });
            _nextId += 1;
        }
        Cap();
    }

    public void Clear() => _records = new List<CallRecord>();

    private void Cap()
    {
        if (_records.Count > MaxRecords) _records.RemoveRange(MaxRecords, _records.Count - MaxRecords);
    }

    /// <summary>outcome null: answered if it was, else nothing to record.</summary>
    private void Close(Outcome? outcome, DateTimeOffset now)
    {
        var c = Current;
        if (c is null) return;
        Current = null;
        _gaveUp = false;
        Outcome result;
        if (c.AnsweredAt is { } answeredAt)
            result = new Outcome.Answered(Math.Max(0, (now - answeredAt).TotalMilliseconds / 1000));
        else if (outcome is not null)
            result = outcome;
        else
            return;
        _records.Insert(0, new CallRecord(_nextId, c.Peer, c.Direction, c.Video, c.StartedAt, result));
        _nextId += 1;
        Cap();
    }
}

/// <summary>Swift PhoneEvent.logKind.</summary>
public static class CallHistoryLog
{
    public static LogKind LogKind(PhoneEvent e) => e switch
    {
        PhoneEvent.Registered or PhoneEvent.Stopped => Demo.Core.LogKind.Registration,
        PhoneEvent.RegistrationFailed or PhoneEvent.RegistrationLost or PhoneEvent.Failed or PhoneEvent.HoldFailed => Demo.Core.LogKind.Error,
        PhoneEvent.Calling or PhoneEvent.Ringing or PhoneEvent.Incoming or PhoneEvent.Answered or PhoneEvent.Ended => Demo.Core.LogKind.Call,
        PhoneEvent.Held or PhoneEvent.Resumed or PhoneEvent.RemoteHold or PhoneEvent.RemoteResume => Demo.Core.LogKind.Hold,
        PhoneEvent.Cancelled => Demo.Core.LogKind.Warning,
        PhoneEvent.Unknown => Demo.Core.LogKind.Info,
        _ => throw new ArgumentOutOfRangeException(nameof(e)),
    };
}
