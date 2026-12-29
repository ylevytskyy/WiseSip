using System.Threading.Channels;
using WiseSip.Internal;

namespace WiseSip.Tests;

/// <summary>
/// The Core as the tests want it: it says only what a test sends, records every command it receives, and refuses a
/// command with the error a test names. Dial hands out the ids 1, 2, ... and does not send the created event itself
/// (a test sends it, before or after the dial has returned).
/// </summary>
internal sealed class FakeCore : ICoreBridge, IPhoneKey
{
    private readonly nint _key;

    /// <summary>Runs whenever <see cref="Key"/> is read, before it is returned.</summary>
    public Action? OnKey { get; set; }

    /// <summary>The raw phone pointer a Bridge names; a test gives each fake its own.</summary>
    public nint Key
    {
        get
        {
            OnKey?.Invoke();
            return _key;
        }
        init => _key = value;
    }

    private readonly Channel<CoreInput> _inputs = Channel.CreateUnbounded<CoreInput>();
    private readonly object _gate = new();
    private readonly List<string> _commands = new();
    private readonly Dictionary<string, PhoneError> _refusals = new();
    private ulong _nextId = 1;
    private Task? _stop;

    /// <summary>When true, Dial posts the call's created event and waits until the phone has taken it off the channel before it returns its id.</summary>
    public bool CreatedBeforeDialReturns { get; set; }

    /// <summary>When set, the stop is over only after it; the Core's events go on until then.</summary>
    public Task? StopHeld { get; set; }

    /// <summary>Runs in StopAsync, before it begins the stop and returns its task.</summary>
    public Action? OnStopAsked { get; set; }

    /// <summary>Runs inside Dial, when the Core has made the call and has not returned its id.</summary>
    public Action? OnDial { get; set; }

    public ChannelReader<CoreInput> Queue => _inputs.Reader;

    public bool Post(CoreInput input) => _inputs.Writer.TryWrite(input);

    /// <summary>The commands received, in order, as "dial:2003:True", "hang_up:1", "stop" and so on.</summary>
    public IReadOnlyList<string> Commands
    {
        get { lock (_gate) return _commands.ToArray(); }
    }

    public (int Audio, int Video)? Inputs { get; private set; }

    public bool? Muted { get; private set; }

    /// <summary>Makes every later command of that name ("hold", "hang_up", ...) fail with <paramref name="error"/>.</summary>
    public void Refuse(string command, PhoneError error)
    {
        lock (_gate) _refusals[command] = error;
    }

    // ---- What the Core says ----------------------------------------------------------------------

    public static Registration Registered { get; } = new(RegistrationState.Registered, ExpiresSeconds: 300);

    public void SendRegistration(Registration registration) =>
        Post(new CoreEvent(CoreEventKind.Registration, CoreChange.None, registration, null));

    public void SendCall(CoreChange change, CallSnapshot call, Registration? registration = null, CoreStream stream = CoreStream.None) =>
        Post(new CoreEvent(CoreEventKind.Call, change, registration ?? Registered, call, stream));

    public static CallSnapshot Incoming(ulong id, string remote = "sip:2001@127.0.0.1") =>
        new(id, CallDirection.Incoming, CallState.Incoming, Video: true, Held: false, RemoteHeld: false, Answered: false, End: null, remote, $"call-id-{id}");

    public static CallSnapshot Outgoing(ulong id, string target = "2003") =>
        new(id, CallDirection.Outgoing, CallState.Calling, Video: true, Held: false, RemoteHeld: false, Answered: false, End: null, target, $"call-id-{id}");

    public static CallSnapshot Answered(CallSnapshot call, bool video = true) =>
        call with { State = CallState.Active, Answered = true, Video = video };

    public static CallSnapshot Ended(CallSnapshot call, CallEndKind kind, int? sipStatus = null) =>
        call with { State = CallState.Ended, End = new CallEnd(kind, sipStatus, $"fake: {kind}") };

    private void Post(CoreEvent ev) => Post(new CoreInput(ev, null));

    // ---- What the phone asks ---------------------------------------------------------------------

    private void Receive(string command, string detail = "")
    {
        PhoneError? refusal = null;
        lock (_gate)
        {
            _commands.Add(detail.Length == 0 ? command : $"{command}:{detail}");
            if (_refusals.TryGetValue(command, out PhoneError error)) refusal = error;
        }
        if (refusal is { } e) throw new PhoneException(e, $"fake core refuses {command}: {e}");
    }

    public ulong Dial(string target, bool video)
    {
        Receive("dial", $"{target}:{video}");
        ulong id;
        lock (_gate) id = _nextId++;
        OnDial?.Invoke();
        if (CreatedBeforeDialReturns)
        {
            SendCall(CoreChange.Created, Outgoing(id, target) with { Video = video });
            var wait = System.Diagnostics.Stopwatch.StartNew();
            while (_inputs.Reader.Count > 0 && wait.Elapsed < TimeSpan.FromSeconds(5)) Thread.Sleep(1);
            Thread.Sleep(100); // the phone has taken the event off the channel; this is the time it needs to apply it
        }
        return id;
    }

    public void Answer(ulong call, bool video) => Receive("answer", $"{call}:{video}");
    public void Decline(ulong call) => Receive("decline", $"{call}");
    public void HangUp(ulong call) => Receive("hang_up", $"{call}");
    public void Hold(ulong call) => Receive("hold", $"{call}");
    public void Resume(ulong call) => Receive("resume", $"{call}");
    public void SendDtmf(ulong call, string digits) => Receive("dtmf", $"{call}:{digits}");

    public CallStats GetStats(ulong call)
    {
        Receive("stats", $"{call}");
        return new CallStats(true, TimeSpan.FromSeconds(3), 150, 149, 1, 90, 89, 45, 44, 2, 0, 0, 4096);
    }

    public void SetMuted(bool muted)
    {
        Receive("mute", $"{muted}");
        Muted = muted;
    }

    public void SetCameraEnabled(bool enabled) => Receive("camera", $"{enabled}");

    public void SetInputs(int audio, int video)
    {
        Receive("inputs", $"{audio}:{video}");
        Inputs = (audio, video);
    }

    public void SetIceServers(IReadOnlyList<IceServer> servers) => Receive("ice_servers", string.Join(",", servers.Select(s => s.Host)));

    public void NetworkChanged() => Receive("network_changed", "");

    public Task StopAsync()
    {
        OnStopAsked?.Invoke();
        lock (_gate)
        {
            return _stop ??= Task.Run(async () =>
            {
                if (StopHeld is { } held) await held;
                Receive("stop");
                SendRegistrationStopped();
                _inputs.Writer.TryComplete();
            });
        }
    }

    /// <summary>The Core's events end with a fault, after those that were sent.</summary>
    public void Fault(Exception e) => _inputs.Writer.TryComplete(e);

    /// <summary>The Core's stopped event on its own, as after a lost registration (the channel stays open until StopAsync).</summary>
    public void SendStoppedEvent() => SendRegistrationStopped();

    private void SendRegistrationStopped()
    {
        var stopped = new Registration(RegistrationState.Stopped);
        Post(new CoreEvent(CoreEventKind.Stopped, CoreChange.None, stopped, null));
    }
}

/// <summary>Stalls the first that comes by until it is released (or a test ends), and then looks at what has happened meanwhile.</summary>
internal sealed class Stall : IDisposable
{
    private readonly ManualResetEventSlim _reached = new();
    private readonly Hold _hold = new();
    private int _came;

    /// <summary>Runs as the stalled one goes on.</summary>
    public Action GoesOn { get; set; } = static () => { };

    public void Here()
    {
        if (Interlocked.Exchange(ref _came, 1) != 0) return;
        _reached.Set();
        _hold.Task.Wait();
        GoesOn();
    }

    public bool Reached(TimeSpan patience) => _reached.Wait(patience);
    public void Release() => _hold.Release();
    public void Dispose() => Release();
}

/// <summary>Holds something up until it is released. Declared after what it holds up, so a test that fails releases it before that is disposed.</summary>
internal sealed class Hold : IDisposable
{
    private readonly TaskCompletionSource _released = new(TaskCreationOptions.RunContinuationsAsynchronously);
    public Task Task => _released.Task;
    public void Release() => _released.TrySetResult();
    public void Dispose() => Release();
}

/// <summary>The Bridge as the tests want it: it records every command, refuses one with the error a test names, and says only what a test sends.</summary>
internal sealed class FakeBridge : IBridgeCore
{
    private readonly object _gate = new();
    private readonly List<string> _commands = new();
    private readonly Dictionary<string, PhoneError> _refusals = new();
    private Task? _stop;

    /// <summary>Runs inside every command but the audio and the stop.</summary>
    public Action? OnRoute { get; set; }

    /// <summary>Runs in every PushAudio, before it is recorded or refused.</summary>
    public Action? OnPushAudio { get; set; }

    /// <summary>Runs when the Bridge is stopped, before it records "stop".</summary>
    public Action? OnStop { get; set; }

    public event Action<nint, LegMode>? Mode;
    public event Action<ReadOnlyMemory<short>, int>? Audio;

    public IReadOnlyList<string> Commands
    {
        get { lock (_gate) return _commands.ToArray(); }
    }

    /// <summary>The phone keys and calls of the last merge.</summary>
    public IReadOnlyList<(nint Phone, ulong Call)> Merged { get; private set; } = Array.Empty<(nint, ulong)>();

    public void Refuse(string command, PhoneError error)
    {
        lock (_gate) _refusals[command] = error;
    }

    /// <summary>Takes back <see cref="Refuse"/>.</summary>
    public void Accept(string command)
    {
        lock (_gate) _refusals.Remove(command);
    }

    public void SendMode(nint phone, LegMode mode) => Mode?.Invoke(phone, mode);

    public void SendAudio(short[] samples, int rate) => Audio?.Invoke(samples, rate);

    private void Receive(string command, string detail = "")
    {
        PhoneError? refusal = null;
        lock (_gate)
        {
            _commands.Add(detail.Length == 0 ? command : $"{command}:{detail}");
            if (_refusals.TryGetValue(command, out PhoneError error)) refusal = error;
        }
        if (refusal is { } e) throw new PhoneException(e, $"fake bridge refuses {command}: {e}");
        if (command is not ("push_audio" or "stop")) OnRoute?.Invoke();
    }

    public void PushAudio(ReadOnlySpan<short> samples, int sampleRate, int channels)
    {
        OnPushAudio?.Invoke();
        Receive("push_audio", $"{samples.Length}:{sampleRate}:{channels}");
    }

    public void Focus(nint phone, ulong call) => Receive("focus", $"{phone}/{call}");
    public void Split(nint phone, ulong call) => Receive("split", $"{phone}/{call}");
    public void Hold(nint phone, ulong call) => Receive("hold", $"{phone}/{call}");

    public void Merge(IReadOnlyList<(nint Phone, ulong Call)> calls)
    {
        Receive("merge", string.Join(",", calls.Select(c => $"{c.Phone}/{c.Call}")));
        Merged = calls.ToArray();
    }

    public Task StopAsync()
    {
        lock (_gate)
        {
            if (_stop is { IsFaulted: false }) return _stop;
            return _stop = Task.Run(() => // also after a refusal, as the real one
            {
                OnStop?.Invoke();
                Receive("stop");
            });
        }
    }
}
