using System.Diagnostics;
using System.Text.Json;

namespace WiseSip.Tests.Conformance;

internal enum ScenarioResult
{
    Pass,
    Skip,
    Fail,
}

internal sealed record ScenarioOutcome(string Name, ScenarioResult Result, string Reason = "", int ToneRate = 0);

/// <summary>
/// The conformance runner of the C# SDK: it plays the scenarios of <c>conformance/scenarios</c> through the public API
/// (<see cref="Phone"/> and <see cref="Call"/>, with the app's own views of them: their property changes and their frame
/// streams) as <c>conformance/README.md</c> says. The one step that is not public API is a command with no call to act
/// on: the README says it passes call id 0, which the public API cannot, so the runner sends it to the phone's core.
/// </summary>
internal sealed class ScenarioRunner
{
    private int _toneRate;

    private static readonly string[] ServerKinds = { "testproxy", "pbx" };

    private static readonly Dictionary<string, RegistrationState> RegistrationStates = new()
    {
        ["registering"] = RegistrationState.Registering,
        ["registered"] = RegistrationState.Registered,
        ["failed"] = RegistrationState.Failed,
        ["lost"] = RegistrationState.Lost,
        ["stopped"] = RegistrationState.Stopped,
    };

    private static readonly Dictionary<string, CallState> CallStates = new()
    {
        ["calling"] = CallState.Calling,
        ["ringing"] = CallState.Ringing,
        ["incoming"] = CallState.Incoming,
        ["active"] = CallState.Active,
        ["ended"] = CallState.Ended,
    };

    private static readonly Dictionary<string, CallEndKind> Ends = new()
    {
        ["local_hangup"] = CallEndKind.LocalHangup,
        ["remote_hangup"] = CallEndKind.RemoteHangup,
        ["declined"] = CallEndKind.Declined,
        ["busy"] = CallEndKind.Busy,
        ["not_found"] = CallEndKind.NotFound,
        ["rejected"] = CallEndKind.Rejected,
        ["no_answer"] = CallEndKind.NoAnswer,
        ["cancelled"] = CallEndKind.Cancelled,
        ["missed"] = CallEndKind.Missed,
        ["local_declined"] = CallEndKind.LocalDeclined,
        ["network"] = CallEndKind.Network,
        ["media"] = CallEndKind.Media,
        ["invalid_target"] = CallEndKind.InvalidTarget,
        ["media_timeout"] = CallEndKind.MediaTimeout,
        ["session_expired"] = CallEndKind.SessionExpired,
        ["no_ack"] = CallEndKind.NoAck,
        ["registration_lost"] = CallEndKind.RegistrationLost,
        ["phone_stopped"] = CallEndKind.PhoneStopped,
    };

    private static readonly Dictionary<string, PhoneError> Errors = new()
    {
        ["invalid_argument"] = PhoneError.InvalidArgument,
        ["stopped"] = PhoneError.Stopped,
        ["not_registered"] = PhoneError.NotRegistered,
        ["busy"] = PhoneError.Busy,
        ["no_such_call"] = PhoneError.NoSuchCall,
        ["wrong_state"] = PhoneError.WrongState,
        ["unsupported"] = PhoneError.Unsupported,
        ["in_callback"] = PhoneError.InCallback,
        ["merged"] = PhoneError.Merged,
        ["not_merged"] = PhoneError.NotMerged,
    };

    private static readonly Dictionary<string, LegMode> LegModes = new()
    {
        ["idle"] = LegMode.Idle,
        ["held"] = LegMode.Held,
        ["private"] = LegMode.Private,
        ["merged"] = LegMode.Merged,
    };

    private static readonly string[] PhoneNames = { "a", "b", "c", "d" };

    private const int MinUsers = 2, MaxUsers = 4, DefaultWindowMs = 500, MinWindowMs = 400, MaxWindowMs = 5000;

    private readonly TestServer _server;
    private readonly Action<string> _write;

    /// <exception cref="ArgumentException">The server's kind is not <c>testproxy</c> or <c>pbx</c> (a run fails before it plays anything rather than skip every scenario), or the server has fewer than two or more than four users.</exception>
    public ScenarioRunner(TestServer server, Action<string> write)
    {
        if (!ServerKinds.Contains(server.Kind)) throw new ArgumentException($"the server kind is \"{server.Kind}\", not testproxy or pbx", nameof(server));
        if (server.Users.Count is < MinUsers or > MaxUsers) throw new ArgumentException($"{MinUsers} to {MaxUsers} users are needed (phones a to d), not {server.Users.Count}", nameof(server));
        _server = server;
        _write = write;
    }

    // ---- The format ------------------------------------------------------------------------------

    private sealed class FormatError(string message) : Exception(message);

    private static string Name(Dictionary<string, PhoneError> table, PhoneError error) =>
        table.FirstOrDefault(pair => pair.Value == error).Key ?? error.ToString();

    /// <summary>The fields of one JSON object; whatever is not taken is an unknown field (a key that is given twice is one too).</summary>
    private sealed class Fields
    {
        private readonly List<(string Name, JsonElement Value)> _items = new();

        public Fields(JsonElement element)
        {
            if (element.ValueKind != JsonValueKind.Object) throw new FormatError("not an object");
            foreach (JsonProperty property in element.EnumerateObject()) _items.Add((property.Name, property.Value));
        }

        public JsonElement? Take(string name)
        {
            int at = _items.FindIndex(item => item.Name == name);
            if (at < 0) return null;
            JsonElement value = _items[at].Value;
            _items.RemoveAt(at);
            return value;
        }

        public string? String(string name) => Take(name) switch
        {
            null => null,
            { ValueKind: JsonValueKind.String } value => value.GetString(),
            _ => throw new FormatError($"field \"{name}\" is not a string"),
        };

        public bool? Boolean(string name) => Take(name) switch
        {
            null => null,
            { ValueKind: JsonValueKind.True } => true,
            { ValueKind: JsonValueKind.False } => false,
            _ => throw new FormatError($"field \"{name}\" is not true or false"),
        };

        public long? Count(string name) => Take(name) switch
        {
            null => null,
            { ValueKind: JsonValueKind.Number } value when value.TryGetInt64(out long count) && count >= 0 => count,
            _ => throw new FormatError($"field \"{name}\" is not a whole number of 0 or more"),
        };

        /// <summary>A tone: a whole number of Hz from 1 to 3999.</summary>
        public int? Tone(string name) => Count(name) switch
        {
            null => null,
            { } hz when hz is < 1 or > 3999 => throw new FormatError($"field \"{name}\" is not between 1 and 3999 Hz"),
            { } hz => (int)hz,
        };

        /// <summary>A list of phones, at least one, none twice.</summary>
        public IReadOnlyList<int> Phones(string name)
        {
            if (Take(name) is not { ValueKind: JsonValueKind.Array } list) throw new FormatError($"field \"{name}\" is missing or is not a list");
            var phones = new List<int>();
            foreach (JsonElement item in list.EnumerateArray())
            {
                if (item.ValueKind != JsonValueKind.String) throw new FormatError($"a phone of \"{name}\" is not a string");
                int phone = PhoneOf(item.GetString());
                if (phones.Contains(phone)) throw new FormatError($"\"{name}\" names phone {PhoneNames[phone]} twice");
                phones.Add(phone);
            }
            if (phones.Count == 0) throw new FormatError($"\"{name}\" is empty");
            return phones;
        }

        public T Required<T>(string name, T? value) where T : struct =>
            value ?? throw new FormatError($"missing field \"{name}\"");

        public string Required(string name, string? value) =>
            value ?? throw new FormatError($"missing field \"{name}\"");

        public void Finish()
        {
            if (_items.Count > 0) throw new FormatError($"unknown field \"{_items[0].Name}\"");
        }
    }

    private enum Act
    {
        Start,
        Dial,
        Answer,
        Decline,
        HangUp,
        Hold,
        Resume,
        Dtmf,
        Mute,
        Camera,
        Stop,
        Wait,
        Bridge,
        Merge,
        Split,
        Focus,
        BridgeHold,
    }

    /// <summary>The ends an <c>expect call</c> accepts: one list for every server, or a list for each kind.</summary>
    private sealed record EndSpec(IReadOnlyList<CallEndKind>? Any, IReadOnlyDictionary<string, IReadOnlyList<CallEndKind>>? PerKind)
    {
        public IReadOnlyList<CallEndKind>? For(string kind) => Any ?? (PerKind!.TryGetValue(kind, out var list) ? list : null);
    }

    private abstract record Step;

    private sealed record DoStep(int Phone, Act Act, PhoneError? Error, bool Flag = false, string? Text = null, int Other = 0, long Milliseconds = 0, IReadOnlyList<int>? Phones = null, int ToneHz = 0) : Step;

    private abstract record Wanted;

    private sealed record WantRegistration(RegistrationState State) : Wanted;

    private sealed record WantCall(CallState State, bool? Video, bool? Held, bool? RemoteHeld, EndSpec? Ends) : Wanted;

    private sealed record WantMedia(long AudioFrames, long Pictures) : Wanted;

    private sealed record WantTone(bool FromBridge, int Hz, bool Present, int WindowMs) : Wanted;

    private sealed record WantLeg(LegMode Mode) : Wanted;

    private sealed record ExpectStep(int Phone, TimeSpan Within, Wanted What) : Step;

    private sealed record Scenario(string Name, IReadOnlyList<string> Servers, IReadOnlyList<Step> Steps);

    private static int PhoneOf(string? name) => name switch
    {
        "a" => 0,
        "b" => 1,
        "c" => 2,
        "d" => 3,
        null => throw new FormatError("missing field \"phone\""),
        _ => throw new FormatError($"unknown phone \"{name}\""),
    };

    private static IReadOnlyList<CallEndKind> EndList(JsonElement list)
    {
        var ends = new List<CallEndKind>();
        foreach (JsonElement item in list.EnumerateArray())
        {
            if (item.ValueKind != JsonValueKind.String) throw new FormatError("an end is not a string");
            string name = item.GetString()!;
            if (!Ends.TryGetValue(name, out CallEndKind end)) throw new FormatError($"unknown end \"{name}\"");
            ends.Add(end);
        }
        return ends;
    }

    private static EndSpec EndSpecOf(JsonElement value)
    {
        switch (value.ValueKind)
        {
            case JsonValueKind.Array:
                return new EndSpec(EndList(value), null);
            case JsonValueKind.Object:
                var lists = new Dictionary<string, IReadOnlyList<CallEndKind>>();
                foreach (JsonProperty property in value.EnumerateObject())
                {
                    string kind = property.Name;
                    if (!ServerKinds.Contains(kind)) throw new FormatError($"end names \"{kind}\", which is not a server kind");
                    if (lists.ContainsKey(kind)) throw new FormatError($"end names server {kind} twice");
                    if (property.Value.ValueKind != JsonValueKind.Array) throw new FormatError($"end of server {kind} is not a list");
                    try
                    {
                        lists.Add(kind, EndList(property.Value));
                    }
                    catch (FormatError why)
                    {
                        throw new FormatError($"end of server {kind}: {why.Message}");
                    }
                }
                return new EndSpec(null, lists);
            default:
                throw new FormatError("field \"end\" is not a list of ends or an object");
        }
    }

    private static Step ParseStep(JsonElement element)
    {
        var fields = new Fields(element);
        string? action = fields.String("do"), expect = fields.String("expect");
        if (action is not null && expect is null)
        {
            // A wait cannot be refused, so it has no "error": there the field is an unknown one.
            PhoneError? error = null;
            if (action != "wait" && fields.String("error") is { } errorName)
            {
                if (!Errors.TryGetValue(errorName, out PhoneError named)) throw new FormatError($"unknown command error \"{errorName}\"");
                error = named;
            }
            DoStep step;
            switch (action)
            {
                case "start":
                {
                    int phone = PhoneOf(fields.String("phone"));
                    bool refused = fields.String("account") switch
                    {
                        null => false,
                        "refused" => true,
                        var other => throw new FormatError($"unknown account \"{other}\""),
                    };
                    step = new DoStep(phone, Act.Start, error, Flag: refused, ToneHz: fields.Tone("tone_hz") ?? 0);
                    break;
                }
                case "bridge":
                {
                    IReadOnlyList<int> phones = fields.Phones("phones");
                    step = new DoStep(phones[0], Act.Bridge, error, Phones: phones, ToneHz: fields.Tone("tone_hz") ?? 0);
                    break;
                }
                case "merge":
                {
                    IReadOnlyList<int> phones = fields.Phones("phones");
                    step = new DoStep(phones[0], Act.Merge, error, Phones: phones);
                    break;
                }
                case "split":
                case "focus":
                case "bridge_hold":
                {
                    int phone = PhoneOf(fields.String("phone"));
                    step = new DoStep(phone, action switch { "split" => Act.Split, "focus" => Act.Focus, _ => Act.BridgeHold }, error);
                    break;
                }
                case "dial":
                {
                    int phone = PhoneOf(fields.String("phone"));
                    string? to = fields.String("to"), target = fields.String("target");
                    if ((to is null) == (target is null)) throw new FormatError("dial takes one of \"to\" and \"target\"");
                    bool video = fields.Boolean("video") ?? false;
                    step = to is not null
                        ? new DoStep(phone, Act.Dial, error, Flag: video, Other: PhoneOf(to))
                        : new DoStep(phone, Act.Dial, error, Flag: video, Text: target);
                    break;
                }
                case "answer":
                    step = new DoStep(PhoneOf(fields.String("phone")), Act.Answer, error, Flag: fields.Boolean("video") ?? false);
                    break;
                case "decline":
                case "hang_up":
                case "hold":
                case "resume":
                case "stop":
                {
                    int phone = PhoneOf(fields.String("phone"));
                    Act act = action switch
                    {
                        "decline" => Act.Decline,
                        "hang_up" => Act.HangUp,
                        "hold" => Act.Hold,
                        "resume" => Act.Resume,
                        _ => Act.Stop,
                    };
                    step = new DoStep(phone, act, error);
                    break;
                }
                case "dtmf":
                {
                    int phone = PhoneOf(fields.String("phone"));
                    step = new DoStep(phone, Act.Dtmf, error, Text: fields.Required("digits", fields.String("digits")));
                    break;
                }
                case "mute":
                case "camera":
                {
                    int phone = PhoneOf(fields.String("phone"));
                    bool on = fields.Required("on", fields.Boolean("on"));
                    step = new DoStep(phone, action == "mute" ? Act.Mute : Act.Camera, error, Flag: on);
                    break;
                }
                case "wait":
                    step = new DoStep(0, Act.Wait, error, Milliseconds: fields.Required("ms", fields.Count("ms")));
                    break;
                default:
                    throw new FormatError($"unknown do \"{action}\"");
            }
            fields.Finish();
            return step;
        }
        if (action is null && expect is not null)
        {
            string? phoneName = fields.String("phone");
            // Only a tone may be asked of the Bridge's speaker.
            bool fromBridge = expect == "tone" && phoneName == "bridge";
            int phone = fromBridge ? 0 : PhoneOf(phoneName);
            var within = TimeSpan.FromMilliseconds(fields.Count("within_ms") ?? 10_000);
            Wanted what;
            switch (expect)
            {
                case "registration":
                {
                    string state = fields.Required("state", fields.String("state"));
                    if (!RegistrationStates.TryGetValue(state, out RegistrationState known)) throw new FormatError($"unknown registration state \"{state}\"");
                    what = new WantRegistration(known);
                    break;
                }
                case "call":
                {
                    string state = fields.Required("state", fields.String("state"));
                    if (!CallStates.TryGetValue(state, out CallState known)) throw new FormatError($"unknown call state \"{state}\"");
                    EndSpec? ends = fields.Take("end") is { } end ? EndSpecOf(end) : null;
                    what = new WantCall(known, fields.Boolean("video"), fields.Boolean("held"), fields.Boolean("remote_held"), ends);
                    break;
                }
                case "media":
                    what = new WantMedia(fields.Count("audio_frames_min") ?? 0, fields.Count("pictures_min") ?? 0);
                    break;
                case "tone":
                {
                    int hz = fields.Required("hz", fields.Tone("hz"));
                    bool? present = fields.Boolean("present");
                    long windowMs = fields.Count("window_ms") ?? DefaultWindowMs;
                    if (windowMs < MinWindowMs) throw new FormatError($"field \"window_ms\" is {windowMs}, below {MinWindowMs}");
                    if (windowMs > MaxWindowMs) throw new FormatError($"field \"window_ms\" is {windowMs}, above {MaxWindowMs}");
                    what = new WantTone(fromBridge, hz, fields.Required("present", present), (int)windowMs);
                    break;
                }
                case "leg":
                {
                    string mode = fields.Required("mode", fields.String("mode"));
                    if (!LegModes.TryGetValue(mode, out LegMode known)) throw new FormatError($"unknown leg mode \"{mode}\"");
                    what = new WantLeg(known);
                    break;
                }
                default:
                    throw new FormatError($"unknown expect \"{expect}\"");
            }
            fields.Finish();
            return new ExpectStep(phone, within, what);
        }
        throw new FormatError("a step has exactly one of \"do\" and \"expect\"");
    }

    /// <summary>A scenario, or why it cannot be played (with the number of the step that is wrong).</summary>
    private static Scenario ParseScenario(string text)
    {
        JsonDocument document;
        try
        {
            document = JsonDocument.Parse(text);
        }
        catch (JsonException why)
        {
            throw new FormatError($"bad JSON: {why.Message}");
        }
        using (document)
        {
            var fields = new Fields(document.RootElement);
            string name = fields.Required("name", fields.String("name"));
            var servers = new List<string>();
            if (fields.Take("servers") is not { ValueKind: JsonValueKind.Array } serverList) throw new FormatError("field \"servers\" is not a list");
            foreach (JsonElement item in serverList.EnumerateArray())
            {
                if (item.ValueKind != JsonValueKind.String) throw new FormatError("a server is not a string");
                servers.Add(item.GetString()!);
            }
            if (fields.Take("steps") is not { ValueKind: JsonValueKind.Array } stepList) throw new FormatError("field \"steps\" is not a list");
            fields.Finish();
            var steps = new List<Step>();
            int number = 0;
            foreach (JsonElement item in stepList.EnumerateArray())
            {
                number++;
                try
                {
                    steps.Add(ParseStep(item));
                }
                catch (FormatError why)
                {
                    throw new FormatError($"step {number}: {why.Message}");
                }
            }
            // An end per server kind holds a list for every kind the scenario names.
            for (int i = 0; i < steps.Count; i++)
            {
                if (steps[i] is ExpectStep { What: WantCall { Ends.PerKind: { } lists } } &&
                    servers.FirstOrDefault(kind => !lists.ContainsKey(kind)) is { } missing)
                {
                    throw new FormatError($"step {i + 1}: end has no list for server {missing}");
                }
            }
            // One Bridge, started before the phones that use it.
            var started = new HashSet<int>();
            bool bridged = false;
            for (int i = 0; i < steps.Count; i++)
            {
                if (steps[i] is not DoStep step) continue;
                if (step.Act == Act.Start) started.Add(step.Phone);
                if (step.Act != Act.Bridge) continue;
                if (bridged) throw new FormatError($"step {i + 1}: a scenario has one bridge");
                bridged = true;
                if (step.Phones!.FirstOrDefault(started.Contains, -1) is var late and >= 0)
                {
                    throw new FormatError($"step {i + 1}: bridge names phone {PhoneNames[late]} after its start");
                }
            }
            return new Scenario(name, servers, steps);
        }
    }

    private static IEnumerable<int> PhonesOf(Step step) => step switch
    {
        DoStep { Phones: { } phones } => phones,
        DoStep { Act: Act.Dial, Text: null } dial => new[] { dial.Phone, dial.Other },
        DoStep d => new[] { d.Phone },
        ExpectStep e => new[] { e.Phone },
        _ => Array.Empty<int>(),
    };

    /// <summary>Why a scenario cannot be played with this many users: it names a phone that has none.</summary>
    private static string? SetupError(Scenario scenario, int users)
    {
        for (int i = 0; i < scenario.Steps.Count; i++)
        {
            foreach (int phone in PhonesOf(scenario.Steps[i]))
            {
                if (phone >= users) return $"step {i + 1}: phone {PhoneNames[phone]} has no user (WISESIP_TEST_USERS holds {users})";
            }
        }
        return null;
    }

    /// <summary>
    /// Why a scenario is refused before anything is played, or null when it is good: its format (with the number of the step),
    /// or, with the given number of users, a phone it names that has none (<c>setup: step n: ...</c>). No server is needed.
    /// </summary>
    public static string? Refusal(string json, int users)
    {
        try
        {
            return SetupError(ParseScenario(json), users) is { } why ? $"setup: {why}" : null;
        }
        catch (FormatError why)
        {
            return why.Message;
        }
    }

    // ---- The tone judgement (conformance/README.md, "Several phones and the Bridge") ----------------

    /// <summary>Goertzel power of a window, divided by the square of its length: a sine of amplitude A gives about A^2 / 4 at any length and any rate.</summary>
    internal static class Goertzel
    {
        /// <summary>At or above this power (the README's 4.0e6) a tone is present.</summary>
        public const double TonePresent = 4.0e6;

        /// <summary>Below this power (the README's 4.0e5) a tone is absent.</summary>
        public const double ToneAbsent = 0.4e6;

        public static double Power(ReadOnlySpan<short> samples, int hz, int rate)
        {
            if (samples.IsEmpty) return 0;
            double coefficient = 2 * Math.Cos(2 * Math.PI * hz / rate), s1 = 0, s2 = 0;
            foreach (short sample in samples)
            {
                double s0 = sample + coefficient * s1 - s2;
                s2 = s1;
                s1 = s0;
            }
            double n = samples.Length;
            return (s1 * s1 + s2 * s2 - coefficient * s1 * s2) / (n * n);
        }
    }

    /// <summary>The newest audio a phone or the Bridge's speaker was given: every delivery, silence too, at least ten seconds of it.</summary>
    private sealed class Heard
    {
        private readonly object _gate = new();
        private readonly List<short> _kept = new();
        private long _total;
        private int _rate;

        public void Push(ReadOnlySpan<short> samples, int rate)
        {
            lock (_gate)
            {
                _rate = rate;
                _kept.AddRange(samples.ToArray());
                _total += samples.Length;
                int keep = 10 * rate;
                if (_kept.Count > 2 * keep) _kept.RemoveRange(0, _kept.Count - keep);
            }
        }

        /// <summary>The count of samples received so far: a step's start.</summary>
        public long Mark()
        {
            lock (_gate) return _total;
        }

        /// <summary>The last <paramref name="windowMs"/> of audio when all of it was received after <paramref name="mark"/>; else null and how much has arrived.</summary>
        public (short[]? Window, int Rate, long ArrivedMs) NewestSince(long mark, int windowMs)
        {
            lock (_gate)
            {
                if (_rate == 0) return (null, 0, 0);
                long arrived = _total - mark, needed = (long)windowMs * _rate / 1000;
                if (arrived < needed) return (null, _rate, arrived * 1000 / _rate);
                return (_kept.GetRange(_kept.Count - (int)needed, (int)needed).ToArray(), _rate, arrived * 1000 / _rate);
            }
        }
    }

    // ---- What a run sees of a phone ---------------------------------------------------------------

    private sealed class Watched(Call call)
    {
        public Call Call { get; } = call;
        public int EndedNotices { get; set; }
        public List<string> AfterEnded { get; } = new();
    }

    /// <summary>One of the two phones of a scenario, and everything the run saw of it through its public API.</summary>
    private sealed class Slot(string name, int index)
    {
        private readonly object _gate = new();
        private readonly List<RegistrationState> _registrations = new();
        private readonly Dictionary<ulong, Watched> _watched = new();
        private readonly List<Task> _pumps = new();
        private long _audioFrames, _pictures, _notices, _noticesAtStop = -1;
        private int _stoppedNotices;

        public string Name { get; } = name;
        public int Index { get; } = index;
        public Phone? Phone { get; private set; }
        public bool Stopped { get; private set; }
        public ulong Dialled { get; private set; }
        public Call? DialledCall { get; private set; }
        public Heard Heard { get; } = new();
        public bool OnBridge { get; set; }
        private LegMode? _mode;

        /// <summary>The newest mode the Bridge gave for this phone; null until it has given one.</summary>
        public LegMode? Mode
        {
            get { lock (_gate) return _mode; }
            set { lock (_gate) _mode = value; }
        }

        public long AudioFrames => Interlocked.Read(ref _audioFrames);
        public long Pictures => Interlocked.Read(ref _pictures);

        /// <summary>Follows the phone: the registrations it reports, and every call it lists.</summary>
        public void Attach(Phone phone)
        {
            Phone = phone;
            phone.PropertyChanged += (_, e) =>
            {
                lock (_gate)
                {
                    _notices++;
                    if (e.PropertyName == nameof(Phone.Registration))
                    {
                        RegistrationState state = phone.Registration.State;
                        _registrations.Add(state);
                        if (state == RegistrationState.Stopped) _stoppedNotices++;
                    }
                    foreach (Call call in phone.Calls) Watch(call);
                }
            };
            // What happened before the handler was there is the phone's state now.
            lock (_gate)
            {
                _registrations.Add(phone.Registration.State);
                foreach (Call call in phone.Calls) Watch(call);
            }
        }

        public void Dial(Call call)
        {
            lock (_gate)
            {
                Dialled = call.Id;
                DialledCall = call;
                Watch(call);
            }
        }

        // Called under the gate: hooks the call's changes and starts reading its audio and pictures.
        private void Watch(Call call)
        {
            if (_watched.ContainsKey(call.Id)) return;
            var watched = new Watched(call);
            _watched.Add(call.Id, watched);
            call.PropertyChanged += (_, e) =>
            {
                lock (_gate)
                {
                    _notices++;
                    if (watched.EndedNotices > 0) watched.AfterEnded.Add(e.PropertyName ?? "");
                    else if (e.PropertyName == nameof(Call.State) && call.State == CallState.Ended) watched.EndedNotices++;
                }
            };
            _pumps.Add(Task.Run(async () =>
            {
                try
                {
                    await foreach (AudioFrame frame in call.AudioFrames.ConfigureAwait(false))
                    {
                        Heard.Push(frame.Samples.Span, frame.SampleRate);
                        // The Core plays silence while nothing arrives: only a frame with a non-zero sample counts.
                        foreach (short sample in frame.Samples.Span)
                        {
                            if (sample == 0) continue;
                            Interlocked.Increment(ref _audioFrames);
                            break;
                        }
                    }
                }
                catch (Exception)
                {
                    // The stream ends with the call; nothing else can be said here.
                }
            }));
            _pumps.Add(Task.Run(async () =>
            {
                try
                {
                    await foreach (VideoFrame frame in call.VideoFrames.ConfigureAwait(false))
                    {
                        frame.Dispose();
                        Interlocked.Increment(ref _pictures);
                    }
                }
                catch (Exception)
                {
                }
            }));
        }

        public IReadOnlyList<RegistrationState> Registrations
        {
            get { lock (_gate) return _registrations.ToArray(); }
        }

        /// <summary>The call with the highest id the phone has been told about or has dialled; null when there is none.</summary>
        public Call? Newest()
        {
            if (Phone is not { } phone) return null;
            IReadOnlyList<Call> listed = phone.Calls;
            Call? best = listed.Count == 0 ? null : listed.MaxBy(call => call.Id);
            return DialledCall is { } dialled && (best is null || dialled.Id > best.Id) ? dialled : best;
        }

        public async Task StopAsync()
        {
            await Phone!.StopAsync();
            lock (_gate)
            {
                Stopped = true;
                _noticesAtStop = _notices;
            }
        }

        public async Task FinishPumpsAsync()
        {
            Task[] pumps;
            lock (_gate) pumps = _pumps.ToArray();
            await Task.WhenAll(pumps).WaitAsync(TimeSpan.FromSeconds(10));
        }

        /// <summary>The call invariant as the public API shows it, for a phone that has been stopped.</summary>
        public string? Invariant()
        {
            if (Phone is null) return null;
            lock (_gate)
            {
                // A phone whose registration failed or was lost keeps that state when it stops (the Core says so), so the stopped
                // state is told at most once, not always.
                if (_stoppedNotices > 1) return $"phone {Name}: {_stoppedNotices} notices of the stopped registration, wanted 1 at most";
                if (_notices != _noticesAtStop) return $"phone {Name}: {_notices - _noticesAtStop} property changes after the phone had stopped";
                foreach (Watched watched in _watched.Values)
                {
                    Call call = watched.Call;
                    // The ended state is the call's last notice: its reason and its mode were told before it.
                    bool lastIsEnded = watched.AfterEnded.Count == 0;
                    if (call.State != CallState.Ended || watched.EndedNotices != 1 || !lastIsEnded)
                    {
                        return $"phone {Name}: call {call.Id} is {call.State} with {watched.EndedNotices} notices of its end" +
                               (lastIsEnded ? "" : $" and {string.Join(",", watched.AfterEnded)} changed after it");
                    }
                }
            }
            return null;
        }

        public IEnumerable<string> Observed()
        {
            foreach (Watched watched in _watched.Values.OrderBy(w => w.Call.Id))
            {
                if (watched.Call.End is { } end)
                    yield return $"phone {Name} call {watched.Call.Id} end={Snake(end.Kind)} sip_status={end.SipStatus ?? 0}";
            }
            if (Phone is { Registration: { State: RegistrationState.Failed } failed })
                yield return $"phone {Name} registration failed sip_status={failed.SipStatus ?? 0}";
        }
    }

    private static string Snake(CallEndKind kind) => Ends.FirstOrDefault(pair => pair.Value == kind).Key ?? kind.ToString();

    // ---- Playing ---------------------------------------------------------------------------------

    private sealed class StepFailed(string message) : Exception(message);

    private static string Describe(Call? call) => call is null
        ? "no call"
        : $"state={call.State} video={call.HasVideo} held={call.IsOnHold} remote_held={call.IsRemoteOnHold} end={(call.End is { } e ? Snake(e.Kind) : "none")} sip_status={call.End?.SipStatus ?? 0}";

    /// <summary>The Bridge of a scenario: its <see cref="Accounts"/>, what its speaker was given, and the readers of its streams.</summary>
    private sealed class BridgeRun(Accounts accounts, IReadOnlyList<int> named)
    {
        public Accounts Accounts { get; } = accounts;
        public IReadOnlyList<int> Named { get; } = named;
        public Heard Speaker { get; } = new();
        public List<Task> Pumps { get; } = new();
    }

    /// <summary>The phones a, b, c, d, and the one Bridge a scenario may have.</summary>
    private sealed class Run(Slot[] slots)
    {
        public Slot[] Slots { get; } = slots;
        public BridgeRun? Bridge { get; set; }

        /// <summary>The rate of a judged tone when it was not 8 kHz; 0 when every tone was.</summary>
        public int ToneRate { get; set; }
    }

    private async Task RunStepAsync(int number, Step step, Run run)
    {
        string At(string why) => $"step {number}: {why}";
        switch (step)
        {
            case DoStep d:
                await DoAsync(d, run, At);
                break;
            case ExpectStep e:
                await ExpectAsync(e, run, At);
                break;
        }
    }

    private async Task DoAsync(DoStep step, Run run, Func<string, string> at)
    {
        Slot[] slots = run.Slots;
        Slot slot = slots[step.Phone];
        PhoneError? wanted = step.Error;
        void Check(PhoneError? got, string what)
        {
            if (got == wanted) return;
            string Say(PhoneError? e) => e is { } error ? Name(Errors, error) : "ok";
            throw new StepFailed(at($"{what} on phone {slot.Name}: answered {Say(got)}, wanted {Say(wanted)}"));
        }

        // A command's answer: null when it was accepted, the error when the Core refused it.
        PhoneError? Refusal(Action command)
        {
            try
            {
                command();
                return null;
            }
            catch (PhoneException refused)
            {
                return refused.Error;
            }
        }

        if (step.Act == Act.Wait)
        {
            await Task.Delay(TimeSpan.FromMilliseconds(step.Milliseconds));
            return;
        }
        if (step.Act == Act.Bridge)
        {
            if (run.Bridge is not null) throw new StepFailed(at("the bridge is started twice"));
            PhoneError? got = null;
            Accounts? accounts = null;
            try
            {
                // On a thread of the pool, as the phones are: no SynchronizationContext is current for its callbacks.
                accounts = await Task.Run(() => new Accounts(MediaOptions.Synthetic, step.ToneHz));
            }
            catch (PhoneException refused)
            {
                got = refused.Error;
            }
            if (accounts is not null)
            {
                var bridge = new BridgeRun(accounts, step.Phones!);
                run.Bridge = bridge;
                bridge.Pumps.Add(Task.Run(async () =>
                {
                    try
                    {
                        await foreach (AudioFrame frame in accounts.Speaker.ConfigureAwait(false)) bridge.Speaker.Push(frame.Samples.Span, frame.SampleRate);
                    }
                    catch (Exception)
                    {
                        // The stream ends with the Bridge.
                    }
                }));
                bridge.Pumps.Add(Task.Run(async () =>
                {
                    try
                    {
                        await foreach (AccountEvent change in accounts.Events.ConfigureAwait(false))
                        {
                            if (change is not { Kind: AccountEventKind.Mode, Mode: { } mode }) continue;
                            // The phone of the account, by the user the run gave it (the slot may not hold the phone yet).
                            for (int i = 0; i < slots.Length && i < _server.Users.Count; i++)
                            {
                                if (_server.Users[i].User == change.Account.User) slots[i].Mode = mode;
                            }
                        }
                    }
                    catch (Exception)
                    {
                    }
                }));
            }
            Check(got, "bridge");
            return;
        }
        if (step.Act == Act.Merge)
        {
            if (run.Bridge is not { } merging) throw new StepFailed(at("no bridge was started"));
            var calls = new List<Call>();
            foreach (int named in step.Phones!)
            {
                Slot member = slots[named];
                if (member.Phone is null) throw new StepFailed(at($"phone {member.Name} has not been started"));
                if (member.Newest() is not { } listed)
                {
                    // The Core's answer to a phone with no call, which the public API cannot name (R6).
                    Check(PhoneError.WrongState, "merge");
                    return;
                }
                calls.Add(listed);
            }
            Check(Refusal(() => merging.Accounts.Merge(calls)), "merge");
            return;
        }
        if (step.Act == Act.Start)
        {
            if (slot.Phone is not null) throw new StepFailed(at($"phone {slot.Name} is started twice"));
            (string user, string password) = step.Flag ? ("9999", "wrong") : _server.Users[slot.Index];
            var account = new Account(user, password, _server.Host, _server.Port);
            // The phone is made on a thread of the pool, where no SynchronizationContext is current: its property changes
            // are raised on its own thread, in order, and the run reads them there.
            PhoneError? got = null;
            Phone? phone = null;
            try
            {
                // A phone the bridge step names is started on the Bridge (its inputs are the Bridge's); another has the tone
                // (tone_hz, 440 Hz by default) and the synthetic camera.
                phone = run.Bridge is { } bridge && bridge.Named.Contains(step.Phone)
                    ? await Task.Run(() => bridge.Accounts.Add(account))
                    : await Task.Run(() => new Phone(account, MediaOptions.Synthetic, step.ToneHz));
                slot.OnBridge = run.Bridge is { } joined && joined.Named.Contains(step.Phone);
            }
            catch (PhoneException refused)
            {
                got = refused.Error;
            }
            if (phone is not null) slot.Attach(phone);
            Check(got, "start");
            return;
        }
        if (slot.Phone is null) throw new StepFailed(at($"phone {slot.Name} has not been started"));
        if (slot.Stopped) throw new StepFailed(at($"phone {slot.Name} has been stopped"));
        Phone p = slot.Phone;

        switch (step.Act)
        {
            case Act.Dial:
            {
                string target = step.Text ?? _server.Users[step.Other].User;
                Call? call = null;
                PhoneError? got = Refusal(() => call = p.StartCall(target, step.Flag));
                if (call is not null) slot.Dial(call);
                Check(got, "dial");
                return;
            }
            case Act.Stop:
                await slot.StopAsync(); // a stop is never refused
                Check(null, "stop");
                return;
            case Act.Mute:
                Check(Refusal(() => p.IsMuted = step.Flag), "mute");
                return;
            case Act.Camera:
                Check(Refusal(() => p.IsCameraEnabled = step.Flag), "camera");
                return;
            case Act.Split or Act.Focus or Act.BridgeHold:
            {
                if (run.Bridge is not { } bridge) throw new StepFailed(at("no bridge was started"));
                string name = step.Act == Act.BridgeHold ? "bridge_hold" : step.Act.ToString().ToLowerInvariant();
                if (slot.Newest() is not { } target)
                {
                    Check(PhoneError.WrongState, name); // the Core's answer to a phone with no call (R6)
                    return;
                }
                Check(Refusal(() =>
                {
                    switch (step.Act)
                    {
                        case Act.Split: bridge.Accounts.Split(target); break;
                        case Act.Focus: bridge.Accounts.Focus(target); break;
                        default: bridge.Accounts.Hold(target); break;
                    }
                }), name);
                return;
            }
        }

        // The commands that act on the phone's newest call.
        Call? newest = slot.Newest();
        Action command = step.Act switch
        {
            Act.Answer => () => { if (newest is not null) newest.Answer(step.Flag); else p.Core.Answer(0, step.Flag); },
            Act.Decline => () => { if (newest is not null) newest.Decline(); else p.Core.Decline(0); },
            Act.HangUp => () => { if (newest is not null) newest.HangUp(); else p.Core.HangUp(0); },
            Act.Hold => () => { if (newest is not null) newest.Hold(); else p.Core.Hold(0); },
            Act.Resume => () => { if (newest is not null) newest.Resume(); else p.Core.Resume(0); },
            Act.Dtmf => () => { if (newest is not null) newest.SendDtmf(step.Text!); else p.Core.SendDtmf(0, step.Text!); },
            _ => throw new InvalidOperationException($"{step.Act}"),
        };
        Check(Refusal(command), step.Act.ToString());
    }

    private static string? CallFits(Call? call, WantCall want, string kind, out bool noListForKind)
    {
        noListForKind = false;
        if (call is null) return "no call yet";
        if (call.State != want.State) return $"state is {call.State}";
        if (want.Video is { } video && call.HasVideo != video) return $"video is {call.HasVideo}";
        if (want.Held is { } held && call.IsOnHold != held) return $"held is {call.IsOnHold}";
        if (want.RemoteHeld is { } remote && call.IsRemoteOnHold != remote) return $"remote_held is {call.IsRemoteOnHold}";
        if (want.Ends is { } spec)
        {
            IReadOnlyList<CallEndKind>? list = spec.For(kind);
            if (list is null)
            {
                noListForKind = true;
                return $"no end for server {kind}";
            }
            if (call.End is not { } end || !list.Contains(end.Kind)) return $"end is {(call.End is { } e ? Snake(e.Kind) : "none")}";
        }
        return null;
    }

    private async Task ExpectAsync(ExpectStep step, Run run, Func<string, string> at)
    {
        Slot slot = run.Slots[step.Phone];
        var clock = Stopwatch.StartNew();
        long audio0 = slot.AudioFrames, pictures0 = slot.Pictures;
        // A tone is judged on audio that arrived after the step began.
        Heard? heard = null;
        long mark = 0;
        if (step.What is WantTone tone)
        {
            if (tone.FromBridge)
            {
                heard = (run.Bridge ?? throw new StepFailed(at("no bridge was started"))).Speaker;
            }
            else
            {
                if (slot.Phone is null) throw new StepFailed(at($"phone {slot.Name} has not been started"));
                heard = slot.Heard;
            }
            mark = heard.Mark();
        }
        else if (step.What is WantLeg && slot.Phone is null)
        {
            throw new StepFailed(at($"phone {slot.Name} has not been started"));
        }
        while (true)
        {
            string? why;
            switch (step.What)
            {
                case WantRegistration want:
                    IReadOnlyList<RegistrationState> seen = slot.Registrations;
                    why = seen.Contains(want.State) ? null : $"registrations so far: [{string.Join(", ", seen)}]";
                    break;
                case WantCall want:
                    Call? call = slot.Newest();
                    why = CallFits(call, want, _server.Kind, out bool noList);
                    if (noList) throw new StepFailed(at(why!));
                    if (why is not null) why = $"{why} ({Describe(call)})";
                    break;
                case WantMedia want:
                    if (slot.Phone is null) throw new StepFailed(at($"phone {slot.Name} has not been started"));
                    long audio = slot.AudioFrames - audio0, pictures = slot.Pictures - pictures0;
                    why = audio >= want.AudioFrames && pictures >= want.Pictures
                        ? null
                        : $"audio frames {audio} of {want.AudioFrames}, pictures {pictures} of {want.Pictures}";
                    break;
                case WantTone want:
                    (short[]? window, int rate, long arrivedMs) = heard!.NewestSince(mark, want.WindowMs);
                    if (window is null)
                    {
                        why = $"only {arrivedMs} ms of audio has arrived since the step began, {want.WindowMs} ms are needed";
                        break;
                    }
                    if (rate != 8000) run.ToneRate = rate;
                    double power = Goertzel.Power(window, want.Hz, rate);
                    why = (want.Present && power > Goertzel.TonePresent) || (!want.Present && power < Goertzel.ToneAbsent)
                        ? null
                        : $"power at {want.Hz} Hz is {power:0}, wanted {(want.Present ? "above" : "below")} {(want.Present ? Goertzel.TonePresent : Goertzel.ToneAbsent)}";
                    break;
                case WantLeg want:
                    LegMode? mode = slot.Mode;
                    why = mode == want.Mode ? null : $"the newest mode is {(mode is { } m ? LegModes.First(pair => pair.Value == m).Key : "none yet")}";
                    break;
                default:
                    throw new InvalidOperationException();
            }
            if (why is null) return;
            if (clock.Elapsed >= step.Within)
            {
                throw new StepFailed(at($"expect {step.What.GetType().Name.Replace("Want", "").ToLowerInvariant()} on {(step.What is WantTone { FromBridge: true } ? "the bridge" : $"phone {slot.Name}")} not met within {step.Within.TotalMilliseconds:0} ms: {why}"));
            }
            await Task.Delay(10);
        }
    }

    private async Task<string?> PlayAsync(Scenario scenario)
    {
        var run = new Run(new Slot[] { new("a", 0), new("b", 1), new("c", 2), new("d", 3) });
        _toneRate = 0;
        Slot[] slots = run.Slots;
        string? failure = null;
        try
        {
            for (int i = 0; i < scenario.Steps.Count && failure is null; i++)
            {
                try
                {
                    await RunStepAsync(i + 1, scenario.Steps[i], run);
                }
                catch (StepFailed why)
                {
                    failure = why.Message;
                }
                catch (Exception unexpected)
                {
                    failure = $"step {i + 1}: {unexpected.GetType().Name}: {unexpected.Message}";
                }
            }
        }
        finally
        {
            // The end of every scenario: stop every phone still running, then the Bridge, then the call invariant.
            foreach (Slot slot in slots)
            {
                if (slot.Phone is not null && !slot.Stopped)
                {
                    try
                    {
                        await slot.StopAsync();
                    }
                    catch (Exception why)
                    {
                        failure ??= $"stopping phone {slot.Name}: {why.GetType().Name}: {why.Message}";
                    }
                }
            }
            if (run.Bridge is { } bridge)
            {
                try
                {
                    await bridge.Accounts.StopAsync();
                    await Task.WhenAll(bridge.Pumps).WaitAsync(TimeSpan.FromSeconds(10));
                }
                catch (Exception why)
                {
                    failure ??= $"end of scenario: stopping the bridge: {why.GetType().Name}: {why.Message}";
                }
            }
            foreach (Slot slot in slots)
            {
                try
                {
                    await slot.FinishPumpsAsync();
                }
                catch (Exception why)
                {
                    failure ??= $"the media streams of phone {slot.Name} did not end: {why.GetType().Name}";
                }
            }
        }
        foreach (Slot slot in slots)
        {
            foreach (string line in slot.Observed()) _write($"CONFORMANCE {scenario.Name} OBSERVED {line}");
        }
        _toneRate = run.ToneRate;
        if (failure is not null) return failure;
        if (run.Bridge is { } named && named.Named.FirstOrDefault(i => slots[i].Phone is null, -1) is var unstarted and >= 0)
        {
            return $"end of scenario: the bridge names phone {slots[unstarted].Name}, which was never started";
        }
        foreach (Slot slot in slots)
        {
            if (slot.Invariant() is { } broken) return $"end of scenario: {broken}";
        }
        return null;
    }

    // ---- The entry points -------------------------------------------------------------------------

    /// <summary>Plays one scenario given as JSON; <paramref name="name"/> is what its lines are headed with (the file's name without <c>.json</c>).</summary>
    public async Task<ScenarioOutcome> RunTextAsync(string name, string json)
    {
        Scenario scenario;
        try
        {
            // A scenario is refused before anything is played, on every server kind, also when it would be skipped.
            scenario = ParseScenario(json);
        }
        catch (FormatError why)
        {
            return new ScenarioOutcome(name, ScenarioResult.Fail, why.Message);
        }
        if (!scenario.Servers.Contains(_server.Kind))
        {
            return new ScenarioOutcome(name, ScenarioResult.Skip, $"servers [{string.Join(", ", scenario.Servers)}] lack \"{_server.Kind}\"");
        }
        if (SetupError(scenario, _server.Users.Count) is { } setup) return new ScenarioOutcome(name, ScenarioResult.Fail, $"setup: {setup}");
        string? failure = await PlayAsync(scenario);
        return failure is null ? new ScenarioOutcome(name, ScenarioResult.Pass, ToneRate: _toneRate) : new ScenarioOutcome(name, ScenarioResult.Fail, failure, _toneRate);
    }

    /// <summary>Plays every <c>*.json</c> of the directory in name order and prints the <c>CONFORMANCE</c> lines, the total last.</summary>
    public Task<IReadOnlyList<ScenarioOutcome>> RunDirectoryAsync(string directory) => RunDirectoriesAsync(new[] { directory });

    /// <summary>Plays the directories one after the other (<c>scenarios/</c>, then <c>bridge/</c>), each in name order, with one total at the end.</summary>
    public async Task<IReadOnlyList<ScenarioOutcome>> RunDirectoriesAsync(IEnumerable<string> directories)
    {
        var outcomes = new List<ScenarioOutcome>();
        foreach (string file in directories.SelectMany(directory =>
        {
            string[] files = Directory.GetFiles(directory, "*.json");
            Array.Sort(files, StringComparer.Ordinal);
            return files;
        }))
        {
            ScenarioOutcome outcome = await RunTextAsync(Path.GetFileNameWithoutExtension(file), await File.ReadAllTextAsync(file));
            outcomes.Add(outcome);
            _write(ReportLine(outcome));
        }
        _write($"CONFORMANCE TOTAL {Totals(outcomes)}");
        return outcomes;
    }

    /// <summary>The line of an outcome; a pass names the rate its tones were judged at when it was not 8 kHz.</summary>
    public static string ReportLine(ScenarioOutcome outcome) => outcome.Result switch
    {
        ScenarioResult.Pass => outcome.ToneRate == 0 ? $"CONFORMANCE {outcome.Name} PASS" : $"CONFORMANCE {outcome.Name} PASS tone_rate={outcome.ToneRate}",
        ScenarioResult.Skip => $"CONFORMANCE {outcome.Name} SKIP {outcome.Reason}",
        _ => $"CONFORMANCE {outcome.Name} FAIL {outcome.Reason}",
    };

    public static string Totals(IEnumerable<ScenarioOutcome> outcomes)
    {
        ScenarioOutcome[] all = outcomes.ToArray();
        int Count(ScenarioResult result) => all.Count(outcome => outcome.Result == result);
        return $"pass={Count(ScenarioResult.Pass)} skip={Count(ScenarioResult.Skip)} fail={Count(ScenarioResult.Fail)}";
    }

    /// <summary>A run is good when no scenario failed and at least one passed: a run that skipped them all proved nothing.</summary>
    public static bool IsGood(IEnumerable<ScenarioOutcome> outcomes)
    {
        ScenarioOutcome[] all = outcomes.ToArray();
        return all.Any(outcome => outcome.Result == ScenarioResult.Pass) && all.All(outcome => outcome.Result != ScenarioResult.Fail);
    }
}
