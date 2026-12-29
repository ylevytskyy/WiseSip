using System.Collections.Immutable;
using System.ComponentModel;
using System.Runtime.ExceptionServices;
using System.Threading.Channels;
using WiseSip.Internal;

namespace WiseSip
{
    /// <summary>
    /// One registration and its calls. Every change the Core or its Bridge reports is applied by one loop (a task of the thread pool)
    /// and told through <see cref="PropertyChanged"/>: on the <see cref="SynchronizationContext"/> that was current when
    /// the phone was created, or on the loop's own thread when there was none.
    /// </summary>
    public sealed class Phone : IAsyncDisposable, INotifyPropertyChanged
    {
        private sealed record Model(Registration Registration, ImmutableArray<Call> Calls, Call? Active, Call? Incoming);

        private readonly ICoreBridge _bridge;
        private readonly MediaHub _hub;
        private readonly SynchronizationContext? _context;
        private readonly object _gate = new();
        private Call? _dialled; // the last call dialled here
        private readonly Dictionary<ulong, Call> _byId = new();
        private readonly List<Channel<Call>> _subscribers = new();
        private readonly TaskCompletionSource<Registration> _settled = new(TaskCreationOptions.RunContinuationsAsynchronously);
        private readonly Task _loop;
        private readonly Channel<CoreInput> _inputs = Channel.CreateUnbounded<CoreInput>(new UnboundedChannelOptions { SingleReader = true, SingleWriter = true });
        private ImmutableHashSet<ulong> _over = ImmutableHashSet<ulong>.Empty; // the calls whose end the Core has told, applied or not
        private bool _stopping;
        private Model _model = new(new Registration(RegistrationState.Registering), ImmutableArray<Call>.Empty, null, null);
        private bool _finished;
        private bool _muted;
        private bool _cameraEnabled = true;
        private Task? _stop;
        private LegMode _leg = LegMode.Idle;
        private readonly Action<AccountEventKind, Call?, Registration?, LegMode?>? _tap;

        /// <summary>Starts a phone on <paramref name="account"/> and returns at once: <see cref="Registration"/> says how the registration goes. <paramref name="toneHz"/> above 0 makes the microphone a tone of that frequency.</summary>
        /// <exception cref="PhoneException">The Core would not start (for example, an unknown transport), or the account asks for encrypted media without <see cref="Transport.Tls"/> (<see cref="PhoneError.Unsupported"/>).</exception>
        /// <exception cref="PlatformNotSupportedException"><paramref name="media"/> is <see cref="MediaOptions.Automatic"/>: this package has no devices.</exception>
        public Phone(Account account, MediaOptions media = MediaOptions.Custom, int toneHz = 0) : this(StartCore(account, media, toneHz), media, account)
        {
        }

        /// <summary>Starts a phone and waits until it is registered.</summary>
        /// <exception cref="RegistrationException">The registrar refused or did not answer; the phone has been stopped.</exception>
        /// <exception cref="PhoneException">The phone would not start, as for <see cref="Phone(Account, MediaOptions, int)"/>.</exception>
        /// <exception cref="OperationCanceledException"><paramref name="ct"/> was cancelled; the phone has been stopped.</exception>
        public static async Task<Phone> RegisterAsync(Account account, MediaOptions media = MediaOptions.Custom, CancellationToken ct = default)
        {
            var phone = new Phone(account, media);
            try
            {
                Registration registration = await phone.Settled.WaitAsync(ct).ConfigureAwait(false);
                if (registration.State != RegistrationState.Registered) throw new RegistrationException(registration);
                return phone;
            }
            catch
            {
                await phone.StopAsync().ConfigureAwait(false);
                throw;
            }
        }

        private static ICoreBridge StartCore(Account account, MediaOptions media, int toneHz)
        {
            ArgumentNullException.ThrowIfNull(account);
            ArgumentOutOfRangeException.ThrowIfNegative(toneHz);
            RequireSupported(media);
            return CoreBridge.Start(account, 0, (uint)toneHz);
        }

        private static void RequireSupported(MediaOptions media)
        {
            if (media == MediaOptions.Automatic)
            {
                throw new PlatformNotSupportedException("MediaOptions.Automatic needs the devices of a platform package (WiseSip.Windows); this package has none. Use Custom or Synthetic.");
            }
        }

        internal Phone(ICoreBridge bridge, MediaOptions media, Account? account = null, Action<AccountEventKind, Call?, Registration?, LegMode?>? tap = null, Task? ready = null)
        {
            RequireSupported(media);
            _bridge = bridge;
            Account = account;
            _tap = tap;
            _hub = (bridge as IMediaCore)?.Media ?? new MediaHub();
            _context = SynchronizationContext.Current;
            try
            {
                // What the first call sends: the app's own feeds, or the tone and the synthetic camera.
                if (media == MediaOptions.Synthetic) bridge.SetInputs(audio: 1, video: 1);
                else bridge.SetInputs(audio: 0, video: 0);
            }
            catch
            {
                bridge.StopAsync().GetAwaiter().GetResult();
                throw;
            }
            _ = Task.Run(ReadAsync);
            _loop = Task.Run(() => LoopAsync(ready));
        }

        /// <summary>
        /// Raised for each property that changed, on the context the phone was made on, or on the phone's loop when there was none.
        /// Do not block in a handler (<c>Wait()</c>, <c>Result</c>, a lock that another handler holds): the phone's next change, the end of a call and the
        /// phone's stop wait for it, so a handler that blocks until one of them has come waits for ever. Make the handler <c>async</c> and await instead.
        /// What a handler throws is raised unhandled after every handler has been told everything: on the context, or on the thread pool.
        /// When the context's Post throws for a notice of the phone's loop, the phone goes on: its properties and the events of
        /// <see cref="Accounts"/> still say what changed. Each such failure is written at once with
        /// <see cref="System.Diagnostics.Trace.TraceError(string)"/>; no stop or dispose throws for it. Either the context refused the notice (as one
        /// whose thread has ended may) and it is lost, or the context runs its posts at once and a handler threw: then every handler
        /// was told, and what it threw is in the trace only, not raised unhandled.
        /// </summary>
        public event PropertyChangedEventHandler? PropertyChanged;

        /// <summary>The account this phone registers; null for a phone on a fake Core.</summary>
        public Account? Account { get; }

        internal ICoreBridge Core => _bridge;

        /// <summary>Takes what a handler threw where there is no context: by default it is raised unhandled on the pool (a test looks at it instead).</summary>
        internal Action<Exception> Unhandled { get; set; } = static e =>
            ThreadPool.QueueUserWorkItem(static x => ((ExceptionDispatchInfo)x!).Throw(), ExceptionDispatchInfo.Capture(e));

        /// <summary>Completes with the first registration that is not <see cref="RegistrationState.Registering"/>: what <see cref="RegisterAsync"/> waits for.</summary>
        internal Task<Registration> Settled => _settled.Task;

        /// <summary>The media of a call, which may have arrived before the call's object was made.</summary>
        internal CallMedia MediaFor(ulong call) => _hub.For(call);

        public Registration Registration => Volatile.Read(ref _model).Registration;

        /// <summary>Every call of this phone, in the order the Core told of them; an ended call stays.</summary>
        public IReadOnlyList<Call> Calls => Volatile.Read(ref _model).Calls;

        /// <summary>The call that is active, else the one that is calling or ringing.</summary>
        public Call? ActiveCall => Volatile.Read(ref _model).Active;

        /// <summary>The call that rings here.</summary>
        public Call? IncomingCall => Volatile.Read(ref _model).Incoming;

        /// <summary>
        /// The calls that start ringing here, each once. Every enumeration has its own stream, which begins with the
        /// calls ringing at the moment it was started, and ends when the phone has stopped.
        /// </summary>
        public IAsyncEnumerable<Call> IncomingCalls => new IncomingCallStream(this);

        /// <summary>Silence instead of the microphone. Holds from call to call.</summary>
        /// <exception cref="PhoneException">The Core refused (the phone has stopped); the value is unchanged.</exception>
        public bool IsMuted
        {
            get => Volatile.Read(ref _muted);
            set
            {
                _bridge.SetMuted(value);
                Switched(ref _muted, value, nameof(IsMuted));
            }
        }

        /// <summary>When false, no pictures are sent. Holds from call to call.</summary>
        /// <exception cref="PhoneException">The Core refused (the phone has stopped); the value is unchanged.</exception>
        public bool IsCameraEnabled
        {
            get => Volatile.Read(ref _cameraEnabled);
            set
            {
                _bridge.SetCameraEnabled(value);
                Switched(ref _cameraEnabled, value, nameof(IsCameraEnabled));
            }
        }

        /// <summary>
        /// Replaces the servers for ICE, all of them (the passwords of TURN servers often expire). Calls that begin from now on ask the
        /// new ones; a call that has begun keeps what it got from the old ones. An empty list leaves the phone without a server.
        /// <see cref="Account"/> stays as the phone was started. No effect with <see cref="Ice.Off"/>.
        /// </summary>
        /// <exception cref="PhoneException">
        /// <see cref="PhoneError.InvalidArgument"/>: a host that is neither an address nor a name, a port that is none, a TURN server
        /// without a user or password, a text with a NUL, or a server that is null; <see cref="PhoneError.Unsupported"/>: an unknown kind or a second <see cref="IceServerKind.Stun"/>;
        /// <see cref="PhoneError.Stopped"/>: the phone has stopped. The phone keeps the servers it has.
        /// </exception>
        /// <exception cref="ArgumentNullException">The list is null.</exception>
        public void SetIceServers(IReadOnlyList<IceServer> servers) => _bridge.SetIceServers(servers);

        /// <summary>
        /// The device is on another network now and can reach the server from it: call it when the new network is there, not when the old
        /// one goes. The phone connects anew and registers again, and an answered call goes on as the same call; nothing is heard until
        /// the far end has agreed. A call that has not been answered yet ends. Several calls in a row are one move, to the last network.
        /// </summary>
        /// <exception cref="PhoneException">
        /// <see cref="PhoneError.WrongState"/>: the account does not have <see cref="Account.FollowsNetworkChanges"/>;
        /// <see cref="PhoneError.Stopped"/>: the phone has stopped.
        /// </exception>
        public void NetworkChanged() => _bridge.NetworkChanged();

        // The setter's PropertyChanged goes to the captured context, or, with none, is raised on the thread that set the value.
        private void Switched(ref bool field, bool value, string name)
        {
            bool changed;
            lock (_gate)
            {
                changed = field != value;
                field = value;
            }
            if (!changed) return;
            if (name == nameof(IsCameraEnabled)) RaiseMediaChanged(); // before the app's handlers: the device goes off at once
            var failures = new List<Exception>();
            Notify(this, PropertyChanged, new[] { name }, failures);
            foreach (Exception e in failures) Unhandled(e);
        }

        /// <summary>
        /// Starts a call. The call is listed in <see cref="Calls"/> when the Core's created event has been applied, a moment
        /// after this returns (or before it: the Core may tell of the call before it has returned the id).
        /// </summary>
        /// <exception cref="PhoneException">The Core refused the dial.</exception>
        public Call StartCall(string target, bool video = true)
        {
            ulong id = _bridge.Dial(target, video);
            lock (_gate)
            {
                // The call object is made by whichever comes first, the created event or this return.
                if (!_byId.TryGetValue(id, out Call? call))
                {
                    call = new Call(this, new CallSnapshot(id, CallDirection.Outgoing, CallState.Calling, video, false, false, false, null, target, ""));
                    _byId.Add(id, call);
                    if (_finished) call.Abandon(); // the loop was over before the dial returned
                }
                if (id > (_dialled?.Id ?? 0)) _dialled = call; // two dials may return in the other order
                return call;
            }
        }


        /// <summary>
        /// <see cref="StartCall"/>, then waits until the call is answered. Cancelling <paramref name="ct"/> before that hangs the call up.
        /// </summary>
        /// <exception cref="PhoneException">The Core refused the dial, or (<see cref="PhoneError.Stopped"/>) the phone was over before the Core told of an answer or an end (see <see cref="StopAsync"/>).</exception>
        /// <exception cref="CallFailedException">The call ended before it was answered.</exception>
        public async Task<Call> DialAsync(string target, bool video = true, CancellationToken ct = default)
        {
            ct.ThrowIfCancellationRequested();
            Call call = StartCall(target, video);
            try
            {
                await call.WaitConnectedAsync(ct).ConfigureAwait(false);
            }
            catch (OperationCanceledException)
            {
                call.HangUpQuietly();
                throw;
            }
            return call;
        }

        // ---- The app's media ---------------------------------------------------------------------

        private IMediaCore MediaCore() =>
            _bridge as IMediaCore ?? throw new PhoneException(PhoneError.Unsupported, "This core takes no media from the app.");

        private static PhoneException Invalid(string why) => new(PhoneError.InvalidArgument, why);

        /// <summary>
        /// Gives the phone captured audio (signed 16-bit, interleaved) to send: used by a phone made with
        /// <see cref="MediaOptions.Custom"/>. The Core keeps at most 200 ms; the oldest goes first.
        /// </summary>
        /// <exception cref="PhoneException">The Core refused (a rate other than 8000, 16000, 44100 or 48000, or a channel count other than 1 or 2, is <see cref="PhoneError.Unsupported"/>), or <paramref name="samples"/> is not a whole number of frames.</exception>
        public void PushAudio(ReadOnlySpan<short> samples, int sampleRate, int channels)
        {
            IMediaCore core = MediaCore();
            if (channels <= 0) throw Invalid($"channels is {channels}");
            if (sampleRate <= 0) throw Invalid($"sampleRate is {sampleRate}");
            if (samples.Length % channels != 0) throw Invalid($"{samples.Length} samples are not a whole number of frames of {channels} channels");
            core.PushAudio(samples, sampleRate, channels);
        }

        /// <summary>
        /// Gives the phone one captured picture in a single plane (<see cref="PixelFormat.Bgra"/> or <see cref="PixelFormat.Rgba"/>;
        /// <paramref name="stride"/> bytes a row). The Core turns it upright by <paramref name="rotation"/> degrees clockwise (0, 90,
        /// 180, 270), scales it to 640x480 and sends it: the newest wins, 15 a second at most.
        /// <paramref name="pixels"/> holds <c>stride * (height - 1)</c> plus one row of <c>4 * width</c> bytes at least.
        /// </summary>
        /// <exception cref="PhoneException">The picture does not fit the buffer or the format, or the Core refused (a width or height outside 16 to 4096 or odd is <see cref="PhoneError.Unsupported"/>; <see cref="PhoneError.WrongState"/> while <see cref="IsCameraEnabled"/> is false).</exception>
        public void PushVideo(ReadOnlySpan<byte> pixels, PixelFormat format, int width, int height, int stride, int rotation = 0)
        {
            if (format is not (PixelFormat.Bgra or PixelFormat.Rgba)) throw Invalid($"{format} has more than one plane: use the overload with planes");
            PushVideo(format, width, height, pixels, stride, default, 0, default, 0, rotation);
        }

        /// <summary>
        /// <see cref="PushVideo(ReadOnlySpan{byte}, PixelFormat, int, int, int, int)"/> with the planes of the format and their
        /// strides: <see cref="PixelFormat.I420"/> Y, U and V; <see cref="PixelFormat.Nv12"/> and <see cref="PixelFormat.Nv21"/> Y and
        /// interleaved chroma (the third plane empty); a single-plane format its one plane. Each plane holds
        /// <c>stride * (rows - 1)</c> plus one row at least.
        /// </summary>
        public void PushVideo(PixelFormat format, int width, int height,
            ReadOnlySpan<byte> plane0, int stride0, ReadOnlySpan<byte> plane1, int stride1, ReadOnlySpan<byte> plane2, int stride2, int rotation = 0)
        {
            IMediaCore core = MediaCore();
            if (width <= 0 || height <= 0) throw Invalid($"the picture is {width}x{height}");
            long w = width, h = height, cw = (w + 1) / 2, ch = (h + 1) / 2;
            switch (format)
            {
                case PixelFormat.Bgra:
                case PixelFormat.Rgba:
                    FitsPlane("the plane", plane0, stride0, 4 * w, h);
                    NoPlane("the second plane", plane1);
                    NoPlane("the third plane", plane2);
                    break;
                case PixelFormat.I420:
                    FitsPlane("the Y plane", plane0, stride0, w, h);
                    FitsPlane("the U plane", plane1, stride1, cw, ch);
                    FitsPlane("the V plane", plane2, stride2, cw, ch);
                    break;
                case PixelFormat.Nv12:
                case PixelFormat.Nv21:
                    FitsPlane("the Y plane", plane0, stride0, w, h);
                    FitsPlane("the chroma plane", plane1, stride1, 2 * cw, ch);
                    NoPlane("the third plane", plane2);
                    break;
                default:
                    throw new PhoneException(PhoneError.Unsupported, $"the pixel format {format}");
            }
            core.PushVideo(format, width, height, rotation, plane0, stride0, plane1, stride1, plane2, stride2);

            static void FitsPlane(string which, ReadOnlySpan<byte> plane, int stride, long rowBytes, long rows)
            {
                if (stride < rowBytes) throw Invalid($"{which} has a stride of {stride}, under its row of {rowBytes} bytes");
                long needed = (long)stride * (rows - 1) + rowBytes; // the last row needs no padding
                if (plane.Length < needed) throw Invalid($"{which} holds {plane.Length} bytes, {needed} are needed");
            }

            static void NoPlane(string which, ReadOnlySpan<byte> plane)
            {
                if (!plane.IsEmpty) throw Invalid($"{which} is not used by this format");
            }
        }

        /// <summary>
        /// Ends any call, unregisters, and returns when the Core has stopped and every event has been applied. Safe to call twice.
        /// The devices that only
        /// this phone needs begin to close first, whatever its context does, and nothing more is taken from them; this does not wait for them.
        /// The native stop frees the phone, so it first waits for every call into the Core that is running on this phone: a command, a push
        /// (a large picture takes many milliseconds, more on a busy machine) or <see cref="Call.GetStatsAsync"/> (up to 2 s). Only the task waits for them.
        /// It waits for the handlers of <see cref="PropertyChanged"/> that run on the phone's loop: await it in a handler, never block on it there.
        /// After a stop that succeeded no handler runs on the loop. A phone made on a context has posted every notice by then, and the
        /// context runs them in its turn: code that awaits this on a context that runs its posts in order comes after them, code that
        /// awaits this elsewhere may come before.
        /// A stop that failed is final: it is not tried again, every later call (and <see cref="DisposeAsync"/>) gives the same failure. The phone
        /// still tells what the Core had told before, then nothing more; a call that had not ended keeps the state it had, and the waits for
        /// its answer or its end fail with <see cref="PhoneError.Stopped"/>. Make a new phone to go on.
        /// </summary>
        /// <exception cref="Exception">The Core's stop failed (then this does not wait for the loop), or the Core's events failed. Never for a lost notice (see <see cref="PropertyChanged"/>).</exception>
        public Task StopAsync()
        {
            // Every caller does both, before the lock: whoever asks the Core to stop has begun to close the devices.
            Volatile.Write(ref _stopping, true);
            RaiseMediaChanged();
            lock (_gate) return _stop ??= StopCoreAsync();
        }

        public ValueTask DisposeAsync() => new(StopAsync());

        /// <summary>The <see cref="Accounts"/> that added this phone, also after its removal; null for a phone of its own.</summary>
        internal Accounts? Group { get; init; }

        /// <summary>
        /// Raised for the device's media, which reads <see cref="Calls"/>, <see cref="IsLive"/> and <see cref="IsCameraEnabled"/>
        /// again: after a call or the camera switch changed, when the Core has told the end of a call and when a stop begins. It never needs the
        /// context: it comes before the app's notices, on the thread of the change, with no lock held. The handlers return at once, and run no code of the app.
        /// </summary>
        internal event Action? MediaChanged;

        private void RaiseMediaChanged()
        {
            try
            {
                MediaChanged?.Invoke();
            }
            catch (Exception e)
            {
                Unhandled(e); // it ends neither the loop nor a stop
            }
            Group?.RaiseCallsChanged();
        }

        /// <summary>
        /// The call may use the devices: it is active, the Core has not told its end (also when the loop, which a notice may hold up, has not
        /// applied it yet) and no stop of the phone has begun.
        /// </summary>
        internal bool IsLive(Call call) =>
            call.State == CallState.Active && !Volatile.Read(ref _stopping) && !Volatile.Read(ref _over).Contains(call.Id);

        /// <summary>
        /// Holds off this phone's stop until <see cref="ExitRouting"/>, on the same thread: a command of the Bridge that names the phone
        /// runs between the two, so the phone is not freed under it (the call's id does not protect against that). Nothing but that
        /// command (which waits for no callback and runs no code of the app) may run meanwhile. <see cref="Accounts"/> takes it under its own lock, never the other way round.
        /// </summary>
        internal void EnterRouting() => Monitor.Enter(_gate);

        internal void ExitRouting() => Monitor.Exit(_gate);

        /// <summary>The stop has begun; it cannot begin between <see cref="EnterRouting"/> and <see cref="ExitRouting"/>, and only there may <see cref="RoutingKey"/> be used, on a phone that has not stopped.</summary>
        internal bool RoutingStopped => _stop is not null;

        /// <summary>
        /// What the Bridge's commands name this phone by, when <paramref name="call"/> is its current call as far as the events applied
        /// tell; valid until <see cref="ExitRouting"/>. The Core may know better: the command names the call, and the Core checks it again.
        /// </summary>
        /// <exception cref="PhoneException">
        /// <see cref="PhoneError.NoSuchCall"/> when the call is not the phone's current one; <see cref="PhoneError.InvalidArgument"/> for a
        /// phone with no Bridge.
        /// </exception>
        internal nint RoutingKey(Call call)
        {
            // The newest active call, else the newest that has not ended. The Core takes a dial only when it knows of no call: it has told
            // the end of every call before it tells anything of the dial. So until the dial is listed, a call before it may be over with
            // its end not applied yet. Once it is listed (its end lists it too), all those ends are applied, and an older call that
            // has not ended lives: an incoming call takes its id before the Core knows of it, and wins over the dial that came in between.
            ulong oldest = _dialled is { Listed: false } dialled ? dialled.Id : 0;
            Call? current = _byId.Values.Where(c => c.StagedState != CallState.Ended && c.Id >= oldest)
                .OrderByDescending(c => c.StagedState == CallState.Active).ThenByDescending(c => c.Id).FirstOrDefault();
            if (!ReferenceEquals(call, current)) throw new PhoneException(PhoneError.NoSuchCall, "The call is not its phone's current call.");
            return _bridge is IPhoneKey { Key: not 0 } k ? k.Key : throw Invalid("The call's phone is not in the Bridge.");
        }

        private async Task StopCoreAsync()
        {
            try
            {
                await _bridge.StopAsync().ConfigureAwait(false);
            }
            catch
            {
                // The loop tells what came before and ends. It is not waited for: a handler on it may be waiting for this stop.
                _bridge.Post(CoreInput.End);
                throw;
            }
            await _loop.ConfigureAwait(false);
        }

        /// <summary>The phone's loop: over when everything has been told, also after a stop that failed.</summary>
        internal Task Loop => _loop;

        // ---- The loop --------------------------------------------------------------------------------

        // The Core's events and the Bridge's modes come on two threads. One queue (the Core's), which their callbacks write in the
        // Core's order; ReadAsync hands it on in that order; and one loop that applies each and raises its notices before it takes the next: no notice of a mode is
        // overtaken by the end of its call.

        /// <summary>
        /// Hands what the Core tells to the loop, in its order and as far as the loop reads, and tells the device's media of the end of a
        /// call first: a context or a handler that holds the loop up keeps no device open. It only ever closes a device: the loop opens it.
        /// </summary>
        private async Task ReadAsync()
        {
            try
            {
                await foreach (CoreInput input in _bridge.Queue.ReadAllAsync().ConfigureAwait(false))
                {
                    if (input.Event?.Call is { State: CallState.Ended } ended)
                    {
                        Volatile.Write(ref _over, _over.Add(ended.Id)); // only here
                        RaiseMediaChanged();
                    }
                    _inputs.Writer.TryWrite(input);
                    if (input.Mode is null && input.Event is null or { Kind: CoreEventKind.Stopped }) break; // the loop's last one
                }
                _inputs.Writer.TryComplete();
            }
            catch (Exception e)
            {
                _inputs.Writer.TryComplete(e); // the fault of the Core's events, after what came before it
            }
        }

        /// <summary>Applies nothing before <paramref name="ready"/> (if any) completes: the phone is listed before its first event is told.</summary>
        private async Task LoopAsync(Task? ready)
        {
            if (ready is not null) await ready.ConfigureAwait(false);
            try
            {
                // A fault of the Core's events goes on to StopAsync, after what came before it has been applied.
                await foreach (CoreInput input in _inputs.Reader.ReadAllAsync().ConfigureAwait(false))
                {
                    if (input.Mode is { } mode)
                    {
                        ApplyMode(mode);
                        continue;
                    }
                    if (input.Event is not { } ev) break; // the Core's stop has failed: what it had told by then is all
                    Apply(ev);
                    if (ev.Kind == CoreEventKind.Stopped) break; // the Core has stopped by itself or on StopAsync: nothing follows
                }
            }
            finally
            {
                Finish();
            }
        }

        private void Apply(CoreEvent ev)
        {
            var phoneNames = new List<string>(4);
            Call? changedCall = null;
            bool newIncoming = false;
            Registration? changedRegistration = null;
            List<string> callNames = new();
            List<(Call Call, IReadOnlyList<string> Names)> otherModeChanges;
            bool modeChanged, over;
            lock (_gate)
            {
                Model model = _model;
                Registration registration = ev.Registration;
                ImmutableArray<Call> calls = model.Calls;
                if (registration != model.Registration)
                {
                    phoneNames.Add(nameof(Registration));
                    changedRegistration = registration;
                }

                if (ev.Call is { } snapshot)
                {
                    // The call object is made by whichever comes first, this event or the dial that returns its id.
                    if (!_byId.TryGetValue(snapshot.Id, out Call? call))
                    {
                        call = new Call(this, snapshot);
                        _byId.Add(snapshot.Id, call);
                    }
                    if (!call.Listed)
                    {
                        call.Listed = true;
                        calls = calls.Add(call);
                        phoneNames.Add(nameof(Calls));
                        if (snapshot.Direction == CallDirection.Incoming)
                        {
                            newIncoming = true;
                        }
                    }
                    changedCall = call;
                    callNames = call.Apply(snapshot, ev.Change, ev.Stream).ToList();
                }

                // A dial that comes late beside an active call (the Core ends it at once) does not take its place nor its mode.
                Call? active = calls.LastOrDefault(c => c.StagedState == CallState.Active)
                    ?? calls.LastOrDefault(c => c.StagedState is CallState.Calling or CallState.Ringing);
                Call? incoming = calls.LastOrDefault(c => c.StagedState == CallState.Incoming);
                // The leg's mode goes with the active call: when that call is over, the mode is over.
                if (model.Active is { StagedState: CallState.Ended } && !ReferenceEquals(model.Active, active)) _leg = LegMode.Idle;
                otherModeChanges = StageLeg(calls, active, changedCall, callNames);
                modeChanged = callNames.Contains(nameof(Call.Mode));
                over = changedCall is { StagedState: CallState.Ended };
                // The ended state is the last notice of a call: its end, its mode and whatever else changed are told before it.
                if (over && callNames.Remove(nameof(Call.State))) callNames.Add(nameof(Call.State));
                if (!ReferenceEquals(active, model.Active)) phoneNames.Add(nameof(ActiveCall));
                if (!ReferenceEquals(incoming, model.Incoming)) phoneNames.Add(nameof(IncomingCall));
                // The order of publishing: the model, then the calls (the one that changed last), then what wakes a waiter. Whoever sees a
                // new state or mode, or wakes up, sees everything before it in this order; the notices and events come after the lock.
                Volatile.Write(ref _model, new Model(registration, calls, active, incoming));
                foreach ((Call call, _) in otherModeChanges) call.Settle();
                changedCall?.Settle();
                if (newIncoming) foreach (Channel<Call> subscriber in _subscribers) subscriber.Writer.TryWrite(changedCall!);
                if (registration.State != RegistrationState.Registering) _settled.TrySetResult(registration);
            }

            if (changedCall is not null) RaiseMediaChanged(); // before the notices, which the context may hold up
            var failures = new List<Exception>();
            Tell(this, PropertyChanged, phoneNames, failures);
            if (changedCall is not null) Tell(changedCall, changedCall.PropertyChangedHandler, callNames, failures);
            foreach ((Call call, IReadOnlyList<string> names) in otherModeChanges) Tell(call, call.PropertyChangedHandler, names, failures);

            if (_tap is { } tap)
            {
                if (changedRegistration is not null) tap(AccountEventKind.Registration, null, changedRegistration, null);
                foreach ((Call call, _) in otherModeChanges) TellMode(call);
                if (changedCall is not null)
                {
                    if (modeChanged && over) TellMode(changedCall); // the ended event is the last that names the call
                    // A ringing call gives one incoming event, then one call event for each later change.
                    tap(newIncoming ? AccountEventKind.Incoming : AccountEventKind.Call, changedCall, null, null);
                    if (modeChanged && !over) TellMode(changedCall); // a mode that came before its call was active
                }
            }
            foreach (Exception e in failures) Unhandled(e);
        }

        /// <summary>Tells the call's new mode to the accounts. Only the loop changes a mode, and it has settled this one.</summary>
        private void TellMode(Call call) => _tap?.Invoke(AccountEventKind.Mode, call, null, call.Mode);

        /// <summary>
        /// Gives every call its mode (the phone's lock is held): the leg's mode for the active call, idle for the others. Readers see it
        /// when the caller settles the call. The name of the mode of <paramref name="changed"/> goes into <paramref name="changedNames"/>,
        /// the calls besides it that changed are returned.
        /// </summary>
        private List<(Call Call, IReadOnlyList<string> Names)> StageLeg(ImmutableArray<Call> calls, Call? active, Call? changed, List<string>? changedNames)
        {
            var others = new List<(Call, IReadOnlyList<string>)>();
            foreach (Call call in calls)
            {
                if (!call.SetMode(ReferenceEquals(call, active) ? _leg : LegMode.Idle)) continue;
                if (ReferenceEquals(call, changed) && changedNames is not null) changedNames.Add(nameof(Call.Mode));
                else others.Add((call, new[] { nameof(Call.Mode) }));
            }
            return others;
        }

        /// <summary>Queues the Bridge's mode of this phone's leg for the loop. Once the loop has finished no call can take it, and nothing is told.</summary>
        /// <returns>False when the Core's events are over.</returns>
        internal bool PostMode(LegMode mode) => _bridge.Post(new CoreInput(null, mode));

        /// <summary>
        /// Takes the mode of this phone's leg. It is the active call's only (every other call is idle); with no active call it is
        /// kept for the call that becomes active, and told with it.
        /// </summary>
        private void ApplyMode(LegMode mode)
        {
            List<(Call Call, IReadOnlyList<string> Names)> changes;
            lock (_gate)
            {
                _leg = mode;
                changes = StageLeg(_model.Calls, _model.Active, null, null);
                foreach ((Call call, _) in changes) call.Settle();
            }
            var failures = new List<Exception>();
            foreach ((Call call, IReadOnlyList<string> names) in changes) Tell(call, call.PropertyChangedHandler, names, failures);
            foreach ((Call call, _) in changes) TellMode(call);
            foreach (Exception e in failures) Unhandled(e);
        }

        private void Finish()
        {
            lock (_gate)
            {
                _finished = true;
                _settled.TrySetResult(_model.Registration);
                _hub.CompleteAll();
                foreach (Channel<Call> subscriber in _subscribers) subscriber.Writer.TryComplete();
                _subscribers.Clear();
                foreach (Call call in _byId.Values) call.Abandon(); // last, as every wake: no event can end a call from here on
            }
        }

        /// <summary>The loop's Notify: a Post that throws is traced and does not end the loop. The notice is lost, or (a context that runs its posts at once) a handler threw.</summary>
        private void Tell(object sender, PropertyChangedEventHandler? handler, IReadOnlyList<string> names, List<Exception> failures)
        {
            try
            {
                Notify(sender, handler, names, failures);
            }
            catch (Exception e)
            {
                try
                {
                    System.Diagnostics.Trace.TraceError($"WiseSip: the context's Post threw for the notice of {string.Join(", ", names)} (the notice is lost, or a handler threw in a Post that runs at once): {e}");
                }
                catch (Exception)
                {
                    // A trace listener of the app threw: that must not end the loop either.
                }
            }
        }

        /// <summary>
        /// Raises PropertyChanged for each name, on the captured context or on this thread. What the handlers throw is raised on the
        /// context after all of them have been told, or, with no context, added to <paramref name="failures"/> for the caller to surface.
        /// </summary>
        private void Notify(object sender, PropertyChangedEventHandler? handler, IReadOnlyList<string> names, List<Exception> failures)
        {
            if (handler is null || names.Count == 0) return;
            if (_context is null)
            {
                Raise(handler, sender, names, failures);
                return;
            }
            _context.Post(static state =>
            {
                var (h, s, n) = ((PropertyChangedEventHandler, object, IReadOnlyList<string>))state!;
                var thrown = new List<Exception>();
                Raise(h, s, n, thrown);
                if (thrown.Count == 1) ExceptionDispatchInfo.Throw(thrown[0]);
                if (thrown.Count > 1) throw new AggregateException(thrown);
            }, (handler, sender, names));
        }

        /// <summary>Tells every subscriber every name, whatever the others throw.</summary>
        private static void Raise(PropertyChangedEventHandler handler, object sender, IReadOnlyList<string> names, List<Exception> thrown)
        {
            foreach (string name in names)
            {
                foreach (Delegate subscriber in handler.GetInvocationList())
                {
                    try
                    {
                        ((PropertyChangedEventHandler)subscriber)(sender, new PropertyChangedEventArgs(name));
                    }
                    catch (Exception e)
                    {
                        thrown.Add(e);
                    }
                }
            }
        }

        // ---- Incoming calls --------------------------------------------------------------------------

        private ChannelReader<Call> Subscribe(out Channel<Call> channel)
        {
            channel = Channel.CreateUnbounded<Call>();
            lock (_gate)
            {
                foreach (Call call in _model.Calls)
                {
                    if (call.State == CallState.Incoming) channel.Writer.TryWrite(call);
                }
                if (_finished) channel.Writer.TryComplete();
                else _subscribers.Add(channel);
            }
            return channel.Reader;
        }

        private void Unsubscribe(Channel<Call> channel)
        {
            lock (_gate) _subscribers.Remove(channel);
            channel.Writer.TryComplete();
        }

        private sealed class IncomingCallStream(Phone phone) : IAsyncEnumerable<Call>
        {
            // The subscription is made here, not at the first MoveNext, so that no call is missed in between.
            public IAsyncEnumerator<Call> GetAsyncEnumerator(CancellationToken cancellationToken = default)
            {
                ChannelReader<Call> reader = phone.Subscribe(out Channel<Call> channel);
                return Read(reader, channel, cancellationToken).GetAsyncEnumerator(cancellationToken);
            }

            private async IAsyncEnumerable<Call> Read(ChannelReader<Call> reader, Channel<Call> channel,
                [System.Runtime.CompilerServices.EnumeratorCancellation] CancellationToken ct)
            {
                try
                {
                    await foreach (Call call in reader.ReadAllAsync(ct).ConfigureAwait(false)) yield return call;
                }
                finally
                {
                    phone.Unsubscribe(channel);
                }
            }
        }
    }
}
