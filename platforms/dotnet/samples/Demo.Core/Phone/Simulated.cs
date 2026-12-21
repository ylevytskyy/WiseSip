namespace Demo.Core.Phone;

public sealed record MediaProfile(
    double StartDelayMs, double AudioPps, double AudioLagMs, double VideoLagMs, double VideoFps, double VideoPacketsPerFrame,
    double VideoBytesPerPacket, int KeyframesSent, int PliSent, bool PauseOnHold);

public sealed record MediaOverrides
{
    public double? StartDelayMs { get; init; }
    public double? AudioPps { get; init; }
    public double? AudioLagMs { get; init; }
    public double? VideoLagMs { get; init; }
    public double? VideoFps { get; init; }
    public double? VideoPacketsPerFrame { get; init; }
    public double? VideoBytesPerPacket { get; init; }
    public int? KeyframesSent { get; init; }
    public int? PliSent { get; init; }
    public bool? PauseOnHold { get; init; }
}

public abstract record FarEnd
{
    public sealed record Answer : FarEnd;
    public sealed record Refuse(CallEndKind End, int? SipStatus = null, string? Reason = null) : FarEnd;
}

public sealed class SimulatedOptions
{
    public IClock? Clock { get; set; }
    public double? RegisterDelayMs { get; set; }
    public double? RingDelayMs { get; set; }
    public double? AnswerDelayMs { get; set; }
    public int? Expires { get; set; }
    public Func<Account, (int? Status, string Reason)?>? Registrar { get; set; }
    public Func<string, FarEnd>? FarEnd { get; set; }
    public MediaOverrides? Media { get; set; }
}

/// <summary>The simulated phone (phone/simulated.ts): an IWiseSipPhone with no network, driven by an injected IClock.</summary>
public sealed class SimulatedPhone : IWiseSipPhone
{
    private static readonly Dictionary<CallEndKind, (int Status, string Reason)> Refusals = new()
    {
        [CallEndKind.Declined] = (603, "Decline"),
        [CallEndKind.Busy] = (486, "Busy Here"),
        [CallEndKind.NotFound] = (404, "Not Found"),
        [CallEndKind.Rejected] = (500, "Server Internal Error"),
        [CallEndKind.NoAnswer] = (408, "Request Timeout"),
    };

    private static readonly Dictionary<CallEndKind, string> ReportReason = new()
    {
        [CallEndKind.RemoteHangup] = "remote-bye",
        [CallEndKind.NoAck] = "no-ack",
        [CallEndKind.MediaTimeout] = "media-timeout",
        [CallEndKind.SessionExpired] = "session-expired",
    };

    private static bool IsDtmf(string digits)
    {
        if (digits.Length == 0) return false;
        foreach (var c in digits)
        {
            if (!((c >= '0' && c <= '9') || c == '*' || c == '#' || (c >= 'A' && c <= 'D'))) return false;
        }
        return true;
    }

    private sealed class SimCall
    {
        public required string Id { get; init; }
        public required Leg Leg { get; init; }
        public required Direction Direction { get; init; }
        public required string Remote { get; init; }
        public required string SipCallId { get; init; }
        public CallState State { get; set; }
        public CallEnd? End { get; set; }
        public bool HasVideo { get; set; }
        public bool OfferedVideo { get; init; }
        public bool IsOnHold { get; set; }
        public bool IsRemoteOnHold { get; set; }
        /// <summary>The mode last told.</summary>
        public CallMode Mode { get; set; } = CallMode.Idle;
        public double? ActiveAt { get; set; }
        public double HeldMs { get; set; }
        public double? HeldSince { get; set; }
        public string Digits { get; set; } = "";
        public List<object> Timers { get; set; } = [];
    }

    private sealed class Leg
    {
        public required string Id { get; init; }
        public required Account Account { get; init; }
        public Registration Registration { get; set; } = new Registration.Registering();
        public List<SimCall> Calls { get; set; } = [];
        /// <summary>The Bridge's mode of the leg: idle exactly when it carries no active call.</summary>
        public CallMode Mode { get; set; } = CallMode.Idle;
        public bool Muted { get; set; }
        public bool Camera { get; set; } = true;
        public int NextCall { get; set; } = 1;
        public List<object> Timers { get; set; } = [];
    }

    private static SimCall? NewestActive(Leg leg) => leg.Calls.LastOrDefault(c => c.State == CallState.Active);

    /// <summary>The call a routing command can mean: the newest active one, else the newest that is not over.</summary>
    private static SimCall? CurrentCall(Leg leg) => NewestActive(leg) ?? (leg.Calls.Count > 0 ? leg.Calls[^1] : null);

    private readonly IClock _clock;
    private readonly double _registerDelayMs;
    private readonly double _ringDelayMs;
    private readonly double _answerDelayMs;
    private readonly int _expires;
    private readonly Func<Account, (int? Status, string Reason)?> _registrar;
    private readonly Func<string, FarEnd> _farEnd;
    private readonly MediaProfile _media;

    private AccountsOptions? _session;
    private List<Leg> _legs = [];
    private readonly Dictionary<string, SimCall> _live = [];
    /// <summary>Every call id ever given: an id that is not live but was is "no such call"; one never given is invalid.</summary>
    private readonly HashSet<string> _issued = [];
    private int _sipCalls;
    private readonly List<Action<PhoneEvent>> _listeners = [];
    private readonly Queue<PhoneEvent> _queue = new();
    private bool _draining;

    public SimulatedPhone(SimulatedOptions? options = null)
    {
        options ??= new SimulatedOptions();
        _clock = options.Clock ?? new SystemClock(SynchronizationContext.Current);
        _registerDelayMs = options.RegisterDelayMs ?? 300;
        _ringDelayMs = options.RingDelayMs ?? 500;
        _answerDelayMs = options.AnswerDelayMs ?? 1500;
        _expires = options.Expires ?? 3599;
        _registrar = options.Registrar ?? (_ => null);
        _farEnd = options.FarEnd ?? (_ => new FarEnd.Answer());
        var o = options.Media ?? new MediaOverrides();
        _media = new MediaProfile(
            o.StartDelayMs ?? 0, o.AudioPps ?? 50, o.AudioLagMs ?? 0, o.VideoLagMs ?? 0, o.VideoFps ?? 15, o.VideoPacketsPerFrame ?? 1,
            o.VideoBytesPerPacket ?? 800, o.KeyframesSent ?? 1, o.PliSent ?? 0, o.PauseOnHold ?? false);
    }

    // A throw inside a TS async method is a rejected promise; these keep that, and every method completes synchronously.
    private static Task Run(Action body)
    {
        try { body(); return Task.CompletedTask; }
        catch (Exception e) { return Task.FromException(e); }
    }

    private static Task<T> Run<T>(Func<T> body)
    {
        try { return Task.FromResult(body()); }
        catch (Exception e) { return Task.FromException<T>(e); }
    }

    // MARK: Accounts

    public Task CreateAccounts(AccountsOptions options) => Run(() =>
    {
        if (_session is not null) throw new PhoneException(PhoneError.InvalidArgument);
        _session = options;
    });

    public Task<PhoneError?> Stop() => Run<PhoneError?>(() =>
    {
        if (_session is null) return null;
        _session = null;
        foreach (var leg in _legs.ToList()) StopLeg(leg);
        _legs = [];
        Sync();
        return null;
    });

    public Task<IReadOnlyList<Account>> List() => Run<IReadOnlyList<Account>>(() => _legs.Select(l => l.Account).ToList());

    public Task<IReadOnlyList<CallInfo>> Calls() =>
        Run<IReadOnlyList<CallInfo>>(() => _legs.SelectMany(l => l.Calls.Select(Info)).ToList());

    public Task<string> Add(Account account) => Run(() =>
    {
        RequireSession();
        var id = PhoneTypes.PhoneIdOf(account.User, account.Domain);
        if (_legs.Any(l => l.Id == id)) throw new PhoneException(PhoneError.InvalidArgument);
        var leg = new Leg { Id = id, Account = account };
        _legs.Add(leg);
        leg.Timers.Add(_clock.SetTimeout(() => AnswerRegistration(leg), _registerDelayMs));
        return id;
    });

    public Task Remove(string phone) => Run(() =>
    {
        RequireSession();
        var leg = _legs.Find(l => l.Id == phone);
        if (leg is null) return;
        _legs = _legs.Where(l => l != leg).ToList();
        StopLeg(leg);
        Sync();
    });

    // MARK: Calls

    public Task<string> StartCall(string phone, string target, bool video) => Run(() =>
    {
        RequireSession();
        var leg = _legs.Find(l => l.Id == phone);
        if (leg is null || target == "") throw new PhoneException(PhoneError.InvalidArgument);
        if (leg.Registration is not Registration.Registered) throw new PhoneException(PhoneError.NotRegistered);
        var call = CreateCall(leg, Direction.Outgoing, target, video, CallState.Calling);
        Emit(new PhoneEvent.CallEvent(leg.Id, Info(call)));
        var answer = _farEnd(target);
        if (answer is FarEnd.Refuse refuse)
        {
            var (status, reason) = Refusals.TryGetValue(refuse.End, out var known) ? ((int?)known.Status, known.Reason) : (null, "");
            var sipStatus = refuse.SipStatus ?? status;
            var why = refuse.Reason ?? reason;
            if (refuse.End == CallEndKind.NoAnswer)
            {
                call.Timers.Add(_clock.SetTimeout(() => Ring(call), _ringDelayMs));
                call.Timers.Add(_clock.SetTimeout(() => Finish(call, refuse.End, sipStatus, why), _ringDelayMs + _answerDelayMs));
            }
            else
            {
                call.Timers.Add(_clock.SetTimeout(() => Finish(call, refuse.End, sipStatus, why), _ringDelayMs));
            }
        }
        else
        {
            call.Timers.Add(_clock.SetTimeout(() => Ring(call), _ringDelayMs));
            call.Timers.Add(_clock.SetTimeout(() => FarAnswer(call), _ringDelayMs + _answerDelayMs));
        }
        return call.Id;
    });

    public Task Answer(string call, bool video) => Run(() =>
    {
        var c = CallFor(call);
        if (c.State != CallState.Incoming) throw new PhoneException(PhoneError.WrongState);
        BecomeActive(c, c.OfferedVideo && video);
    });

    public Task Decline(string call) => Run(() =>
    {
        var c = CallFor(call);
        if (c.State != CallState.Incoming) throw new PhoneException(PhoneError.WrongState);
        Finish(c, CallEndKind.LocalDeclined);
        Sync();
    });

    public Task HangUp(string call) => Run(() =>
    {
        var c = CallFor(call);
        var kind = c.State == CallState.Active ? CallEndKind.LocalHangup
            : c.Direction == Direction.Outgoing ? CallEndKind.Cancelled : CallEndKind.LocalDeclined;
        Finish(c, kind);
        Sync();
    });

    public Task Hold(string call) => Run(() =>
    {
        var leg = Routed(call).Leg;
        if (leg.Mode == CallMode.Idle) throw new PhoneException(PhoneError.WrongState);
        if (leg.Mode == CallMode.Merged) throw new PhoneException(PhoneError.Merged);
        leg.Mode = CallMode.Held;
        Sync();
    });

    public Task Resume(string call) => Run(() =>
    {
        var c = Routed(call);
        if (c.Leg.Mode != CallMode.Held) throw new PhoneException(PhoneError.WrongState);
        MakePrivate(c.Leg);
        Sync();
    });

    public Task SendDtmf(string call, string digits) => Run(() =>
    {
        var c = CallFor(call);
        if (!IsDtmf(digits)) throw new PhoneException(PhoneError.InvalidArgument);
        if (c.State != CallState.Active) throw new PhoneException(PhoneError.WrongState);
        c.Digits += digits;
    });

    public Task Merge(IReadOnlyList<string> calls) => Run(() =>
    {
        RequireSession();
        // Every call is checked before anything changes; with several causes the error is the same wherever the calls stand:
        // invalidArgument (a call of no phone here) first, then stopped, then noSuchCall.
        static int Rank(PhoneError error) => error == PhoneError.InvalidArgument ? 0 : error == PhoneError.Stopped ? 1 : 2;
        PhoneError? worst = null;
        var found = new List<SimCall>();
        foreach (var id in calls)
        {
            try { found.Add(Routed(id)); }
            catch (PhoneException e)
            {
                if (worst is null || Rank(e.Error) < Rank(worst.Value)) worst = e.Error;
            }
        }
        if (worst is not null) throw new PhoneException(worst.Value);
        var legs = found.Select(c => c.Leg).Distinct().ToList();
        if (legs.Any(l => l.Mode == CallMode.Idle)) throw new PhoneException(PhoneError.WrongState);
        if (legs.Count < 2) throw new PhoneException(PhoneError.NotMerged);
        foreach (var leg in _legs)
        {
            if (legs.Contains(leg)) leg.Mode = CallMode.Merged;
            else if (leg.Mode != CallMode.Idle) leg.Mode = CallMode.Held;
        }
        Sync();
    });

    public Task Split(string call) => Run(() =>
    {
        var c = Routed(call);
        if (c.Leg.Mode == CallMode.Idle) throw new PhoneException(PhoneError.WrongState);
        if (c.Leg.Mode != CallMode.Merged) throw new PhoneException(PhoneError.NotMerged);
        MakePrivate(c.Leg);
        Sync();
    });

    public Task Focus(string call) => Run(() =>
    {
        var c = Routed(call);
        if (c.Leg.Mode == CallMode.Idle) throw new PhoneException(PhoneError.WrongState);
        MakePrivate(c.Leg);
        Sync();
    });

    public Task SetMuted(string phone, bool muted) => Run(() => { LegFor(phone).Muted = muted; });

    public Task SetCameraEnabled(string phone, bool enabled) => Run(() => { LegFor(phone).Camera = enabled; });

    public Task<CallStats?> Stats(string call) => Run<CallStats?>(() =>
    {
        if (!_live.TryGetValue(call, out var c) || c.ActiveAt is null) return null;
        var now = _clock.Now();
        var durationMs = Math.Max(0, now - c.ActiveAt.Value);
        var m = _media;
        var held = m.PauseOnHold ? c.HeldMs + (c.HeldSince is null ? 0 : now - c.HeldSince.Value) : 0;
        // The time packets have flowed, and the part of it that has arrived.
        var flowed = Math.Max(0, durationMs - m.StartDelayMs - held);
        var heard = Math.Max(0, flowed - m.AudioLagMs);
        var seen = Math.Max(0, flowed - m.VideoLagMs);
        double Frames(double ms) => c.HasVideo ? ms * m.VideoFps / 1000 : 0;
        long Packets(double ms) => (long)Math.Floor(Frames(ms) * m.VideoPacketsPerFrame);
        return new CallStats(
            c.HasVideo, durationMs, (long)Math.Floor(flowed * m.AudioPps / 1000), (long)Math.Floor(heard * m.AudioPps / 1000), 0,
            Packets(flowed), Packets(seen), (long)Math.Floor(Frames(flowed)), (long)Math.Floor(Frames(seen)),
            c.HasVideo ? m.KeyframesSent : 0, c.HasVideo ? m.PliSent : 0, 0, Packets(flowed) * (long)m.VideoBytesPerPacket);
    });

    public Action Subscribe(Action<PhoneEvent> listener)
    {
        if (!_listeners.Contains(listener)) _listeners.Add(listener);
        return () => _listeners.Remove(listener);
    }

    // MARK: Controls of the far side (a test or a launch script; not part of IWiseSipPhone)

    /// <summary>A call arrives at phone and rings until it is answered, declined, hung up or ended by FarHangUp.</summary>
    public string InjectIncoming(string phone, string remote, bool video)
    {
        RequireSession();
        var leg = _legs.Find(l => l.Id == phone) ?? throw new PhoneException(PhoneError.InvalidArgument);
        var call = CreateCall(leg, Direction.Incoming, remote, video, CallState.Incoming);
        Emit(new PhoneEvent.IncomingEvent(leg.Id, Info(call)));
        return call.Id;
    }

    /// <summary>The far end ends the call: "missed" while it rings here, "remoteHangup" otherwise (or the kind given).</summary>
    public void FarHangUp(string call, CallEndKind? kind = null)
    {
        var c = CallFor(call);
        var ringingHere = c.Direction == Direction.Incoming && c.State == CallState.Incoming;
        // TS: (kind && refusals[kind]) || [null, '']; refusals has no entry for an unset kind.
        int? status = null;
        var reason = "";
        if (kind is { } k && Refusals.TryGetValue(k, out var known)) (status, reason) = (known.Status, known.Reason);
        Finish(c, kind ?? (ringingHere ? CallEndKind.Missed : CallEndKind.RemoteHangup), status, reason);
        Sync();
    }

    /// <summary>The far end puts us on hold or takes us off it.</summary>
    public void SetRemoteHold(string call, bool held)
    {
        var c = CallFor(call);
        if (c.State != CallState.Active) throw new PhoneException(PhoneError.WrongState);
        if (c.IsRemoteOnHold == held) return;
        c.IsRemoteOnHold = held;
        Emit(new PhoneEvent.CallEvent(c.Leg.Id, Info(c)));
    }

    /// <summary>The registration of a phone is lost: it says so and its calls end with registrationLost.</summary>
    public void LoseRegistration(string phone, string reason)
    {
        var leg = LegFor(phone);
        foreach (var call in leg.Calls.ToList()) Finish(call, CallEndKind.RegistrationLost);
        SetRegistration(leg, new Registration.Lost(reason));
        Sync();
    }

    /// <summary>Makes the call look as if it had been answered ms earlier (the counters and the duration follow).</summary>
    public void Backdate(string call, double ms)
    {
        var c = CallFor(call);
        if (c.ActiveAt is not null) c.ActiveAt -= ms;
    }

    public bool IsMuted(string phone) => LegFor(phone).Muted;

    public bool IsCameraEnabled(string phone) => LegFor(phone).Camera;

    /// <summary>The digits sent on the call so far.</summary>
    public string SentDigits(string call) => CallFor(call).Digits;

    /// <summary>
    /// The calls of PhoneModel.installPreviewTiles (PhoneModel.swift, debug builds): 2 to 4 active incoming calls, on phones
    /// 1171 to 1174 at 127.0.0.1, from Alice Moreau, Bohdan Kovalenko, Chen Wei and Dana Okafor; the first two and the fourth
    /// merged, the third held; the first three with a picture; answered 20, 27, 34 and 41 seconds ago. Any other count: nothing.
    /// It adds the phones that are missing.
    /// </summary>
    public async Task<IReadOnlyList<string>> InstallPreviewCalls(int count)
    {
        if (count < 2 || count > 4) return [];
        RequireSession();
        (CallMode Mode, bool Video)[] kinds = [(CallMode.Merged, true), (CallMode.Merged, true), (CallMode.Held, true), (CallMode.Merged, false)];
        string[] names = ["Alice Moreau", "Bohdan Kovalenko", "Chen Wei", "Dana Okafor"];
        var ids = new List<string>();
        for (var index = 0; index < count; index++)
        {
            var account = new Account("11" + (71 + index).ToString(System.Globalization.CultureInfo.InvariantCulture), "", "127.0.0.1", 5070, Transport.Udp, null);
            var id = PhoneTypes.PhoneIdOf(account.User, account.Domain);
            var phone = _legs.Any(l => l.Id == id) ? id : await Add(account);
            ids.Add(InjectIncoming(phone, names[index], kinds[index].Video));
        }
        for (var index = count - 1; index >= 0; index--)
        {
            await Answer(ids[index], kinds[index].Video);
            Backdate(ids[index], (20 + index * 7) * 1000);
        }
        await Merge(ids.Where((_, index) => kinds[index].Mode == CallMode.Merged).ToList());
        return ids;
    }

    // MARK: Inside

    private void RequireSession()
    {
        if (_session is null) throw new PhoneException(PhoneError.Stopped);
    }

    private Leg LegFor(string phone)
    {
        RequireSession();
        return _legs.Find(l => l.Id == phone) ?? throw new PhoneException(PhoneError.InvalidArgument);
    }

    /// <summary>A call that is here; noSuchCall for one that was and is gone, invalidArgument for one never given.</summary>
    private SimCall CallFor(string id)
    {
        RequireSession();
        if (_live.TryGetValue(id, out var call)) return call;
        throw new PhoneException(_issued.Contains(id) ? PhoneError.NoSuchCall : PhoneError.InvalidArgument);
    }

    /// <summary>The call of a routing command: it must be its phone's current call.</summary>
    private SimCall Routed(string id)
    {
        var call = CallFor(id);
        if (CurrentCall(call.Leg) != call) throw new PhoneException(PhoneError.NoSuchCall);
        return call;
    }

    private SimCall CreateCall(Leg leg, Direction direction, string remote, bool video, CallState state)
    {
        var call = new SimCall
        {
            Id = leg.Id + "/" + (leg.NextCall++).ToString(System.Globalization.CultureInfo.InvariantCulture),
            Leg = leg,
            Direction = direction,
            Remote = remote,
            SipCallId = "sim-" + (++_sipCalls).ToString(System.Globalization.CultureInfo.InvariantCulture) + "@sim.invalid",
            State = state,
            HasVideo = video,
            OfferedVideo = video,
        };
        leg.Calls.Add(call);
        _live[call.Id] = call;
        _issued.Add(call.Id);
        return call;
    }

    private static CallInfo Info(SimCall c) => new(
        c.Id, c.Leg.Id, c.Direction, c.Remote, c.SipCallId, c.State, c.End, c.HasVideo, c.IsOnHold, c.IsRemoteOnHold, c.Mode);

    private void AnswerRegistration(Leg leg)
    {
        var refusal = _registrar(leg.Account);
        SetRegistration(leg, refusal is { } r ? new Registration.Failed(r.Status, r.Reason) : new Registration.Registered(_expires));
    }

    /// <summary>A change only; the stop that follows a failure or a loss does not wipe out why it was (Phone.setRegistration).</summary>
    private void SetRegistration(Leg leg, Registration next)
    {
        if (next is Registration.Stopped && leg.Registration is Registration.Failed or Registration.Lost) return;
        if (leg.Registration.Equals(next)) return;
        leg.Registration = next;
        Emit(new PhoneEvent.RegistrationEvent(leg.Id, next));
    }

    /// <summary>The phone is stopped (removed, or the whole Accounts): its timers go, its calls end, its registration is stopped.</summary>
    private void StopLeg(Leg leg)
    {
        foreach (var timer in leg.Timers) _clock.ClearTimeout(timer);
        leg.Timers = [];
        foreach (var call in leg.Calls.ToList()) Finish(call, CallEndKind.PhoneStopped);
        SetRegistration(leg, new Registration.Stopped());
    }

    private void Ring(SimCall call)
    {
        if (call.State != CallState.Calling) return;
        call.State = CallState.Ringing;
        Emit(new PhoneEvent.CallEvent(call.Leg.Id, Info(call)));
    }

    private void FarAnswer(SimCall call)
    {
        if (call.State != CallState.Calling && call.State != CallState.Ringing) return;
        BecomeActive(call, call.OfferedVideo);
    }

    /// <summary>The call is answered: it is told, then the Bridge gives it the focus.</summary>
    private void BecomeActive(SimCall call, bool video)
    {
        foreach (var timer in call.Timers) _clock.ClearTimeout(timer);
        call.Timers = [];
        call.State = CallState.Active;
        call.HasVideo = video;
        call.ActiveAt = _clock.Now();
        Emit(new PhoneEvent.CallEvent(call.Leg.Id, Info(call)));
        MakePrivate(call.Leg);
        Sync();
    }

    /// <summary>The call is over. The caller runs Sync() afterwards.</summary>
    private void Finish(SimCall call, CallEndKind kind, int? sipStatus = null, string reason = "")
    {
        if (call.State == CallState.Ended) return;
        foreach (var timer in call.Timers) _clock.ClearTimeout(timer);
        call.Timers = [];
        var leg = call.Leg;
        var carried = NewestActive(leg) == call;
        var answered = call.ActiveAt is not null;
        var seconds = answered ? Math.Max(0, _clock.Now() - call.ActiveAt!.Value) : 0;
        var packets = (long)Math.Floor(seconds * _media.AudioPps / 1000);
        var inv = System.Globalization.CultureInfo.InvariantCulture;
        var report = answered
            ? "ENDED reason=" + (ReportReason.TryGetValue(kind, out var word) ? word : "local-bye") + " duration=" + (seconds / 1000).ToString("F1", inv) +
              " rtp_sent=" + packets.ToString(inv) + " rtp_received=" + packets.ToString(inv) + " rtp_lost=0"
            : "";
        if (call.Mode != CallMode.Idle)
        {
            call.Mode = CallMode.Idle;
            Emit(new PhoneEvent.ModeEvent(leg.Id, call.Id, CallMode.Idle));
        }
        call.State = CallState.Ended;
        call.End = new CallEnd(kind, sipStatus, reason, report);
        leg.Calls = leg.Calls.Where(c => c != call).ToList();
        _live.Remove(call.Id);
        Emit(new PhoneEvent.CallEvent(leg.Id, Info(call)));
        if (carried) leg.Mode = NewestActive(leg) is not null ? CallMode.Held : CallMode.Idle;
        DissolveLoneMerge();
    }

    /// <summary>The Bridge: a leg gets the focus and every other leg with a call is held.</summary>
    private void MakePrivate(Leg leg)
    {
        foreach (var other in _legs)
        {
            if (other == leg) other.Mode = CallMode.Private;
            else if (other.Mode != CallMode.Idle) other.Mode = CallMode.Held;
        }
        if (!_legs.Contains(leg)) leg.Mode = CallMode.Private;
    }

    /// <summary>A merged group of one leg is private (bridge.rs lone_merged_leg_becomes_private).</summary>
    private void DissolveLoneMerge()
    {
        var merged = _legs.Where(l => l.Mode == CallMode.Merged).ToList();
        if (merged.Count == 1) merged[0].Mode = CallMode.Private;
    }

    /// <summary>Tells what the Bridge's modes mean for the calls: mode events first, then the hold flags.</summary>
    private void Sync()
    {
        foreach (var leg in _legs.ToList())
        {
            var carried = NewestActive(leg);
            foreach (var call in leg.Calls.ToList())
            {
                var target = call == carried ? leg.Mode : CallMode.Idle;
                if (call.Mode == target) continue;
                call.Mode = target;
                Emit(new PhoneEvent.ModeEvent(leg.Id, call.Id, target));
            }
        }
        foreach (var leg in _legs.ToList())
        {
            var carried = NewestActive(leg);
            if (carried is null) continue;
            var held = leg.Mode == CallMode.Held;
            if (carried.IsOnHold == held) continue;
            carried.IsOnHold = held;
            if (held) carried.HeldSince = _clock.Now();
            else if (carried.HeldSince is not null)
            {
                carried.HeldMs += _clock.Now() - carried.HeldSince.Value;
                carried.HeldSince = null;
            }
            Emit(new PhoneEvent.CallEvent(leg.Id, Info(carried)));
        }
    }

    /// <summary>One event at a time, in order, also when a listener sends a command from inside an event.</summary>
    private void Emit(PhoneEvent e)
    {
        _queue.Enqueue(e);
        if (_draining) return;
        _draining = true;
        try
        {
            while (_queue.TryDequeue(out var next))
            {
                foreach (var listener in _listeners.ToList())
                {
                    try { listener(next); }
                    catch (Exception error) { Console.Error.WriteLine("a phone listener threw: " + error); }
                }
            }
        }
        finally { _draining = false; }
    }
}
