using Demo.Core.Kit;
using Demo.Core.Phone;
using CallState = Demo.Core.Kit.CallState;
using KitEvent = Demo.Core.Kit.PhoneEvent;
using PhoneCallState = Demo.Core.Phone.CallState;
using PhoneEvent = Demo.Core.Phone.PhoneEvent;

namespace Demo.Core.Model;

/// <summary>
/// One switched-on account: what the app tells of its phone (Swift AccountSession.swift; port of model/accountSession.ts). The
/// phone reports what happened as Phone.PhoneEvents; this turns them into the kit's events, which the status and the history
/// reduce, exactly as Swift's reconcile does from the observed Phone and Call.
/// </summary>
public sealed class AccountSession
{
    /// <summary>What the app has told of one call (Swift FollowedCall).</summary>
    private sealed class Followed
    {
        /// <summary>The target as dialled; the phone's snapshots may spell it otherwise.</summary>
        public required string Dialled { get; init; }
        public bool Announced { get; set; }
        public bool Rang { get; set; }
        public bool Answered { get; set; }
        public bool Held { get; set; }
        public bool RemoteHeld { get; set; }
    }

    private static string EndReasonText(CallEnd end) => end.Reason == "" ? end.Kind.TsName() : end.Reason;

    private readonly Func<DateTimeOffset> _now;
    private bool _ended;
    private readonly Dictionary<string, Followed> _followed = [];

    /// <summary>The newest snapshot of each call that is not over, oldest first (insertion order, as the TS Map).</summary>
    private readonly OrderedDictionary<string, CallInfo> _live = new();

    /// <param name="profileId">The saved profile this account comes from; null for a sign-in form that is not saved.</param>
    public AccountSession(string? profileId, string label, Account account, Func<DateTimeOffset> now)
    {
        ProfileId = profileId;
        Label = label;
        Account = account;
        _now = now;
    }

    public string? ProfileId { get; }
    public string Label { get; }
    public Account Account { get; }

    public PhoneStatus Status { get; } = new();
    public CallHistory History { get; } = new();
    public DateTimeOffset? RegisteredAt { get; private set; }

    /// <summary>What the Bridge does with the audio of this account's call.</summary>
    public CallMode Mode { get; private set; } = CallMode.Idle;

    /// <summary>Told every event after Status and History took it.</summary>
    public Action<KitEvent, AccountSession>? OnEvent { get; set; }

    /// <summary>Told after each phone event, whatever changed.</summary>
    public Action<AccountSession>? OnChange { get; set; }

    /// <summary>The newest record id of History the app has merged into its list of all calls.</summary>
    public int MergedThrough { get; set; } = -1;

    /// <summary>user@domain, the key of this account's row on the call board.</summary>
    public string Key => $"{Account.User}@{Account.Domain}";

    public bool IsRegistered => Status.Registration is RegistrationState.Registered;

    public bool HasCall => Status.Call is not CallState.Idle;

    /// <summary>The call that dials, rings out or runs, else the one that rings here (Swift phone.activeCall ?? phone.incomingCall).</summary>
    public CallInfo? CurrentCall
    {
        get
        {
            var newestFirst = _live.Values.Reverse().ToList();
            return newestFirst.FirstOrDefault(c => c.State != PhoneCallState.Incoming)
                ?? newestFirst.FirstOrDefault(c => c.State == PhoneCallState.Incoming);
        }
    }

    /// <summary>The call that is active now (Swift phone.activeCall with state .active).</summary>
    public CallInfo? ActiveCall => CurrentCall is { State: PhoneCallState.Active } call ? call : null;

    /// <summary>The call that rings here.</summary>
    public CallInfo? IncomingCall => _live.Values.Reverse().FirstOrDefault(c => c.State == PhoneCallState.Incoming);

    /// <summary>The row of this account's call, null without a call.</summary>
    public CallRow? Row
    {
        get
        {
            CallPhase phase;
            var video = false;
            var remoteHeld = false;
            switch (Status.Call)
            {
                case CallState.Idle: return null;
                case CallState.Dialing: phase = CallPhase.Dialing; break;
                case CallState.RingingOut: phase = CallPhase.RingingOut; break;
                case CallState.Incoming incoming: phase = CallPhase.Incoming; video = incoming.Video; break;
                case CallState.Active active: phase = CallPhase.Active; video = active.Video; remoteHeld = active.RemoteHeld; break;
                default: throw new InvalidOperationException("unknown call state " + Status.Call);
            }
            var current = History.Current;
            return new CallRow(
                Key,
                Label,
                current?.Peer ?? CurrentCall?.Remote ?? "?",
                current?.Direction ?? Direction.Outgoing,
                phase,
                Mode,
                remoteHeld,
                current?.Video ?? video,
                current?.AnsweredAt);
        }
    }

    /// <summary>We declined the call that rings: the phone tells nothing more of it.</summary>
    public void Declined()
    {
        Status.Declined();
        History.Declined();
    }

    public void HangUpRequested() => History.HangUpRequested();

    /// <summary>Stops following; nothing is told after this.</summary>
    public void End()
    {
        _ended = true;
        _followed.Clear();
        _live.Clear();
    }

    public void Receive(PhoneEvent e)
    {
        if (_ended) return;
        foreach (var kit in Translate(e))
        {
            Status.Apply(kit);
            History.Apply(kit, _now());
            if (kit is KitEvent.Registered) RegisteredAt = _now();
            else if (kit is KitEvent.Stopped) RegisteredAt = null;
            OnEvent?.Invoke(kit, this);
            if (_ended) return;
        }
        Mode = CurrentCall?.Mode ?? CallMode.Idle;
        OnChange?.Invoke(this);
    }

    private List<KitEvent> Translate(PhoneEvent e)
    {
        switch (e)
        {
            case PhoneEvent.RegistrationEvent r:
                return r.Registration switch
                {
                    Registration.Registering => [],
                    Registration.Registered g => [new KitEvent.Registered(g.Expires)],
                    Registration.Failed f => [new KitEvent.RegistrationFailed(f.Status, f.Reason)],
                    Registration.Lost l => [new KitEvent.RegistrationLost(l.Reason)],
                    Registration.Stopped => [new KitEvent.Stopped()],
                    _ => throw new InvalidOperationException("unknown registration " + r.Registration),
                };
            case PhoneEvent.ModeEvent m:
                if (_live.TryGetValue(m.Call, out var call)) _live[call.Id] = call with { Mode = m.Mode };
                return [];
            case PhoneEvent.IncomingEvent i:
                return FollowCall(i.Call);
            case PhoneEvent.CallEvent c:
                return FollowCall(c.Call);
            default:
                throw new InvalidOperationException("unknown phone event " + e);
        }
    }

    /// <summary>What is new in the snapshot of a call since the last one.</summary>
    private List<KitEvent> FollowCall(CallInfo info)
    {
        if (!_followed.TryGetValue(info.Id, out var f))
        {
            f = new Followed { Dialled = info.Remote };
            _followed[info.Id] = f;
        }
        var output = new List<KitEvent>();
        if (!f.Announced)
        {
            f.Announced = true;
            output.Add(info.Direction == Direction.Outgoing
                ? new KitEvent.Calling(f.Dialled, info.HasVideo)
                : new KitEvent.Incoming(info.Remote, info.HasVideo));
        }
        switch (info.State)
        {
            case PhoneCallState.Calling:
            case PhoneCallState.Incoming:
                break;
            case PhoneCallState.Ringing:
                if (!f.Rang)
                {
                    f.Rang = true;
                    output.Add(new KitEvent.Ringing());
                }
                break;
            case PhoneCallState.Active:
                if (!f.Answered)
                {
                    f.Answered = true;
                    output.Add(new KitEvent.Answered(info.HasVideo));
                }
                if (info.IsOnHold != f.Held)
                {
                    f.Held = info.IsOnHold;
                    output.Add(info.IsOnHold ? new KitEvent.Held() : new KitEvent.Resumed());
                }
                if (info.IsRemoteOnHold != f.RemoteHeld)
                {
                    f.RemoteHeld = info.IsRemoteOnHold;
                    output.Add(info.IsRemoteOnHold ? new KitEvent.RemoteHold() : new KitEvent.RemoteResume());
                }
                break;
            case PhoneCallState.Ended:
            {
                var end = info.End;
                if (end is null) break;
                // Seen from here the call may have been active and over before the app looked; only an answered call has a report.
                if (f.Answered || end.Report != "")
                {
                    if (!f.Answered) output.Add(new KitEvent.Answered(info.HasVideo));
                    var reason = end.Kind is CallEndKind.LocalHangup or CallEndKind.PhoneStopped
                        ? Kit.EndReason.LocalHangUp
                        : end.Kind == CallEndKind.RemoteHangup ? Kit.EndReason.RemoteHangUp : Kit.EndReason.Other;
                    output.Add(new KitEvent.Ended(reason, end.Report));
                }
                else if (info.Direction == Direction.Incoming)
                {
                    if (end.Kind is CallEndKind.Cancelled or CallEndKind.Missed) output.Add(new KitEvent.Cancelled(info.Remote));
                    else if (end.Kind != CallEndKind.LocalDeclined) output.Add(new KitEvent.Failed(end.SipStatus, EndReasonText(end)));
                }
                else
                {
                    output.Add(new KitEvent.Failed(end.SipStatus, EndReasonText(end)));
                }
                break;
            }
        }
        if (info.State == PhoneCallState.Ended)
        {
            _followed.Remove(info.Id);
            _live.Remove(info.Id);
        }
        else
        {
            _live[info.Id] = info;
        }
        return output;
    }
}
