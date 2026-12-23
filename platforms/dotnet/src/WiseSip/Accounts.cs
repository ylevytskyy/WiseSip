using System.Collections.Immutable;
using System.Runtime.CompilerServices;
using System.Runtime.ExceptionServices;
using System.Threading.Channels;
using WiseSip.Internal;

// BridgeMedia (WiseSip.Windows) listens to Accounts.CallsChanged.
[assembly: InternalsVisibleTo("WiseSip.Windows")]

namespace WiseSip
{
    /// <summary>The mode of a call's leg in the Bridge of <see cref="Accounts"/>.</summary>
    public enum LegMode
    {
        /// <summary>Not in the Bridge's audio.</summary>
        Idle = 0,
        /// <summary>On hold.</summary>
        Held = 1,
        /// <summary>The one call that has the microphone and the speaker.</summary>
        Private = 2,
        /// <summary>Mixed with the other merged calls.</summary>
        Merged = 3,
    }

    public enum AccountEventKind
    {
        /// <summary>The registration of the account changed.</summary>
        Registration,
        /// <summary>A call started ringing on the account (once; it is the only event of the call's first state, a <see cref="Call"/> event follows for each later change).</summary>
        Incoming,
        /// <summary>A call of the account changed.</summary>
        Call,
        /// <summary>The mode of a call changed.</summary>
        Mode,
    }

    /// <summary>
    /// What happened on one account. Call ids are per phone (two phones both have call 1), so every event names its account.
    /// <see cref="Call"/> is set for every kind but <see cref="AccountEventKind.Registration"/>. A <see cref="AccountEventKind.Mode"/> is
    /// told when the mode of a call changes: one that the Bridge gives before the call is active is told after the event of the active
    /// call, and one that is not idle when the call ends gives way to idle first, whichever the Core told first. The
    /// <see cref="AccountEventKind.Call"/> event that says a call has ended is the last one that names it.
    /// </summary>
    public sealed record AccountEvent(Account Account, AccountEventKind Kind, Call? Call = null, Registration? Registration = null, LegMode? Mode = null);

    /// <summary>
    /// Several accounts, each its own <see cref="Phone"/>, whose audio goes through one Bridge: one microphone feed in
    /// (<see cref="PushAudio"/>), one speaker out (<see cref="Speaker"/>, mono at 8000 Hz), and the calls told apart as
    /// private, held or merged into a conference.
    /// </summary>
    public sealed class Accounts : IAsyncDisposable
    {
        private readonly IBridgeCore _bridge;
        private readonly Func<Account, IBridgeCore, ICoreBridge> _start;
        private readonly MediaOptions _media;
        private readonly object _gate = new();
        // Where the modes go. The Bridge's callback takes this lock, so it is only ever held to look up and to queue, never across a call
        // into the Core (_gate is, and the stop of a phone waits for the callback that runs).
        private readonly object _modeGate = new();
        private readonly Dictionary<nint, ICoreBridge> _byKey = new();
        private List<(nint Key, LegMode Mode)>? _early; // while a phone is being started: modes of a key that names none (yet)
        private readonly Channel<AccountEvent> _events = Channel.CreateUnbounded<AccountEvent>();
        private readonly Channel<AudioFrame> _speaker = Channel.CreateBounded<AudioFrame>(
            new BoundedChannelOptions(CallMedia.AudioCapacity) { FullMode = BoundedChannelFullMode.DropOldest });
        private ImmutableArray<Phone> _phones = ImmutableArray<Phone>.Empty;
        private readonly List<(Phone Phone, Task Removal)> _removing = new(); // taken out of _phones; over when the task has completed
        private readonly List<Phone> _lingering = new(); // removed, but their stop failed and their loop had still something to tell
        private Task? _stop;
        private volatile bool _stopping;

        /// <summary>
        /// Starts the Bridge. <paramref name="microphoneToneHz"/> above 0 makes its microphone a tone of that frequency (for tests).
        /// </summary>
        /// <exception cref="PhoneException">The Core would not start the Bridge.</exception>
        /// <exception cref="WiseSipException">The native library cannot be loaded, or is not the one that comes with this package (it lacks a function, or has another version).</exception>
        /// <exception cref="PlatformNotSupportedException"><paramref name="media"/> is <see cref="MediaOptions.Automatic"/>: this package has no devices.</exception>
        public Accounts(MediaOptions media = MediaOptions.Custom, int microphoneToneHz = 0) : this(Open(media, microphoneToneHz), StartPhone, media)
        {
        }

        private static IBridgeCore Open(MediaOptions media, int toneHz)
        {
            ArgumentOutOfRangeException.ThrowIfNegative(toneHz);
            if (media == MediaOptions.Automatic)
            {
                throw new PlatformNotSupportedException("MediaOptions.Automatic needs the devices of a platform package (WiseSip.Windows); this package has none. Use Custom or Synthetic.");
            }
            return NativeBridgeCore.Start((uint)toneHz);
        }

        private static ICoreBridge StartPhone(Account account, IBridgeCore bridge) =>
            CoreBridge.Start(account, ((NativeBridgeCore)bridge).Pointer);

        internal Accounts(IBridgeCore bridge, Func<Account, IBridgeCore, ICoreBridge> start, MediaOptions media)
        {
            _bridge = bridge;
            _start = start;
            _media = media;
            bridge.Mode += OnMode;
            bridge.Audio += (samples, rate) => _speaker.Writer.TryWrite(new AudioFrame(samples, rate));
        }

        /// <summary>
        /// Raised whenever <see cref="Phone.MediaChanged"/> of any phone is (a call or the camera switch changed, the Core told the end of a
        /// call, a stop of the phone began; before the app's notices, and needing no context) and after a phone was added or removed: whoever follows the calls of every
        /// account (the device's media) reads <see cref="Phones"/> again. Also on a thread of its own as a removal and a
        /// <see cref="StopAsync"/> begin, before a phone is asked to stop for it. The handlers return at once: they begin to close the
        /// devices and do not wait for them.
        /// </summary>
        internal event Action? CallsChanged;

        /// <summary>A <see cref="StopAsync"/> has begun; it never goes back. No device is wanted and nothing is taken from one, whatever <see cref="Phones"/> still names.</summary>
        internal bool IsStopping => _stopping;

        internal void RaiseCallsChanged()
        {
            Action? handlers = CallsChanged;
            if (handlers is null) return;
            foreach (Delegate handler in handlers.GetInvocationList())
            {
                try
                {
                    ((Action)handler)();
                }
                catch (Exception e)
                {
                    // A throwing subscriber must not end a phone's loop; the exception is raised unhandled on the pool instead.
                    ThreadPool.QueueUserWorkItem(static x => ((ExceptionDispatchInfo)x!).Throw(), ExceptionDispatchInfo.Capture(e));
                }
            }
        }

        private void ThrowIfStopped()
        {
            if (_stopping) throw new PhoneException(PhoneError.Stopped, "The accounts have been stopped.");
        }

        /// <summary>The phones, in the order they were added. A removed one is out at once; the others stay until a <see cref="StopAsync"/> succeeds (also after one whose Bridge refused to stop), then there are none.</summary>
        public IReadOnlyList<Phone> Phones => _phones;

        /// <summary>The accounts (each is its user and domain, nothing else) of <see cref="Phones"/>, in the same order: they stay listed until a <see cref="StopAsync"/> succeeds, also after one whose Bridge refused to stop.</summary>
        public IReadOnlyList<Account> List => _phones.Select(p => p.Account!).ToList();

        /// <summary>
        /// What happens on every account, in one stream; has ended when a <see cref="StopAsync"/> that succeeded returns, after everything
        /// that was decided. When the stop of a phone failed (also in an earlier <see cref="RemoveAsync"/>), it ends once the Bridge has
        /// stopped and that phone has told all it had: a handler of it that blocks holds the end of the stream up, though a later
        /// <see cref="StopAsync"/> may have succeeded. Readers share the stream: an event goes to one of them. A slow reader holds up
        /// no phone, but a blocked handler of <see cref="Phone.PropertyChanged"/> holds up the events of its phone. Await in a reader
        /// too: one that blocks reads nothing meanwhile.
        /// </summary>
        public IAsyncEnumerable<AccountEvent> Events => _events.Reader.ReadAllAsync();

        /// <summary>The Bridge's mixed audio for the speaker: mono, 20 ms a frame, 50 frames at most (the oldest is dropped). Ends after <see cref="StopAsync"/>.</summary>
        public IAsyncEnumerable<AudioFrame> Speaker => _speaker.Reader.ReadAllAsync();

        private static string Key(Account a) => $"{a.User}@{a.Domain}";

        /// <summary>Starts a phone on the account in the Bridge and returns at once; the registration is told by <see cref="Events"/>.</summary>
        /// <exception cref="PhoneException"><see cref="PhoneError.InvalidArgument"/> when the user and domain are added already, or their phone is still being removed (await <see cref="RemoveAsync"/> first; this does not wait for it); <see cref="PhoneError.Stopped"/> after <see cref="StopAsync"/>; <see cref="PhoneError.Unsupported"/> when the account asks for encrypted media without <see cref="Transport.Tls"/>; or the Core's refusal.</exception>
        public Phone Add(Account account)
        {
            ArgumentNullException.ThrowIfNull(account);
            Phone phone;
            var listed = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            lock (_gate)
            {
                ThrowIfStopped();
                if (_phones.Any(p => Key(p.Account!) == Key(account)))
                {
                    throw new PhoneException(PhoneError.InvalidArgument, $"{Key(account)} is added already");
                }
                if (RemovalOf(account) is not null)
                {
                    throw new PhoneException(PhoneError.InvalidArgument, $"{Key(account)} is still being removed: await RemoveAsync first");
                }
                lock (_modeGate) _early = new();
                try
                {
                    ICoreBridge core = _start(account, _bridge);
                    try
                    {
                        phone = new Phone(core, _media, account, (kind, call, registration, mode) =>
                        {
                            _events.Writer.TryWrite(new AccountEvent(account, kind, call, registration, mode));
                        }, listed.Task) { Group = this };
                    }
                    catch
                    {
                        core.StopAsync().GetAwaiter().GetResult();
                        throw;
                    }
                    if (core is IPhoneKey { Key: var key and not 0 }) Register(key, core);
                }
                finally
                {
                    lock (_modeGate) _early = null;
                }
                _phones = _phones.Add(phone);
                listed.SetResult(); // whoever reads the phone's first event finds it in Phones and List
            }
            RaiseCallsChanged();
            return phone;
        }

        /// <summary>
        /// Stops the phone of the account (its calls end) and takes it out. Nothing happens when the account is not added. It waits for a
        /// Bridge command that names the phone and has begun, so the phone is never freed under it. Like <see cref="Phone.StopAsync"/> it
        /// waits for the phone's handlers: await it in a handler, never block on it there. When the phone's stop fails, the failure is thrown
        /// and is final (see <see cref="Phone.StopAsync"/>): the phone stays out and its stop is not tried again. From the
        /// call of this on, nothing is taken from the devices of WindowsAccounts that no other active call needs. Their close begins
        /// before the phone is asked to stop; this waits for the phone, not for them, so one may still be closing when it returns
        /// (see <see cref="StopAsync"/>). Until the removal is over every call for the account returns
        /// the same task, so a second one waits for the first and has its result, and <see cref="Add"/> refuses the account. After it, failed or not, the
        /// account can be added again.
        /// </summary>
        public Task RemoveAsync(Account account)
        {
            ArgumentNullException.ThrowIfNull(account);
            lock (_gate)
            {
                if (RemovalOf(account) is { } running) return running;
                Phone? phone = _phones.FirstOrDefault(p => Key(p.Account!) == Key(account));
                if (phone is null) return Task.CompletedTask;
                _phones = _phones.Remove(phone);
                Task removal = Begin(() => RemoveCoreAsync(phone)); // not here: no stop begins and no handler runs under the lock
                _removing.Add((phone, removal));
                return removal;
            }
        }

        // On a thread of its own, up to the first wait: a busy pool keeps neither the devices open nor the phones from being asked.
        private static Task Begin(Func<Task> work) =>
            Task.Factory.StartNew(work, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default).Unwrap();

        /// <summary>The removal of the account that is not over yet (the lock is held).</summary>
        private Task? RemovalOf(Account account)
        {
            _removing.RemoveAll(r => r.Removal.IsCompleted);
            return _removing.Where(r => Key(r.Phone.Account!) == Key(account)).Select(r => r.Removal).FirstOrDefault();
        }

        private async Task RemoveCoreAsync(Phone phone)
        {
            RaiseCallsChanged(); // the devices that only this phone needed begin to close; it is asked to stop without waiting for them
            try
            {
                await phone.StopAsync().ConfigureAwait(false);
            }
            finally
            {
                // Not before the stop: until then the Core may still tell its modes, and they are no other phone's. A phone that has got
                // the same handle since keeps it.
                lock (_modeGate)
                {
                    foreach (nint key in _byKey.Where(e => ReferenceEquals(e.Value, phone.Core)).Select(e => e.Key).ToList()) _byKey.Remove(key);
                }
                lock (_gate)
                {
                    if (!phone.Loop.IsCompleted) _lingering.Add(phone);
                }
                RaiseCallsChanged();
            }
        }

        private Phone PhoneOf(Account account)
        {
            ArgumentNullException.ThrowIfNull(account);
            lock (_gate)
            {
                ThrowIfStopped();
                return _phones.FirstOrDefault(p => Key(p.Account!) == Key(account))
                    ?? throw new PhoneException(PhoneError.InvalidArgument, $"{Key(account)} is not added");
            }
        }

        /// <exception cref="PhoneException"><see cref="PhoneError.InvalidArgument"/> for an account that is not added; or the Core refused the dial.</exception>
        public Call StartCall(Account from, string target, bool video = true) => PhoneOf(from).StartCall(target, video);

        /// <summary><see cref="StartCall"/>, then waits until the call is answered (see <see cref="Phone.DialAsync"/>).</summary>
        public Task<Call> DialAsync(Account from, string target, bool video = true, CancellationToken ct = default) =>
            PhoneOf(from).DialAsync(target, video, ct);

        /// <summary>Mixes the calls, each with every other and with the microphone and speaker. Every call is checked before any changes.</summary>
        /// <exception cref="PhoneException">With several causes the first of these is told, wherever the calls are in the list: <see cref="PhoneError.Stopped"/> after <see cref="StopAsync"/>; <see cref="PhoneError.InvalidArgument"/> for a call that is not of these accounts; <see cref="PhoneError.Stopped"/> when the app has stopped a call's phone; <see cref="PhoneError.NoSuchCall"/> when a call has ended, is not its phone's current call or its account has been removed (it never acts on another call, and it does not prove that the call has ended: <see cref="CallState.Ended"/> does); or the Core's refusal, unchanged: <see cref="PhoneError.Merged"/>, <see cref="PhoneError.NotMerged"/>, <see cref="PhoneError.WrongState"/>, <see cref="PhoneError.InvalidArgument"/>.</exception>
        public void Merge(IReadOnlyList<Call> calls)
        {
            ArgumentNullException.ThrowIfNull(calls);
            Route(calls.ToArray(), named => _bridge.Merge(named));
        }

        /// <summary>Takes a merged call out of the conference and makes it the private one. Refused as <see cref="Merge"/>.</summary>
        public void Split(Call call) => Route(new[] { call }, named => _bridge.Split(named[0].Phone, named[0].Call));

        /// <summary>Makes the call the private one (the others are held). Refused as <see cref="Merge"/>.</summary>
        public void Focus(Call call) => Route(new[] { call }, named => _bridge.Focus(named[0].Phone, named[0].Call));

        /// <summary>Holds the call in the Bridge. <see cref="PhoneError.Merged"/> for a merged call: split it first. A call that is held already is no error: when the far end refused the hold it is tried again. Refused as <see cref="Merge"/>.</summary>
        public void Hold(Call call) => Route(new[] { call }, named => _bridge.Hold(named[0].Phone, named[0].Call));

        // The checks and the Bridge command are one step: under the lock, which RemoveAsync takes too, and with the stop of every phone
        // of the command held off, as the app may stop a phone itself. So a phone is never freed between them. Each check goes over all
        // the calls before the next one, which decides the order of the errors; whether the call is still its phone's current one is
        // the Core's to say, as the command names it, and whether there is anything left to do is too (a repeated command may retry
        // what failed on SIP). The Bridge's callbacks only queue, so no lock is held against them; only this takes the locks of several phones, one command at a time.
        private void Route(Call[] calls, Action<IReadOnlyList<(nint Phone, ulong Call)>> command)
        {
            lock (_gate)
            {
                ThrowIfStopped();
                foreach (Call call in calls) ArgumentNullException.ThrowIfNull(call);
                if (calls.Any(c => !ReferenceEquals(c.Owner.Group, this))) throw new PhoneException(PhoneError.InvalidArgument, "A call is not of these accounts.");
                // By the phone, not by the account: when the account was added again, that is another phone.
                List<Phone> listed = calls.Select(c => c.Owner).Distinct().Where(p => _phones.Contains(p)).ToList();
                var entered = new List<Phone>(calls.Length);
                try
                {
                    foreach (Phone phone in listed)
                    {
                        phone.EnterRouting();
                        entered.Add(phone);
                    }
                    if (listed.Any(p => p.RoutingStopped)) throw new PhoneException(PhoneError.Stopped, "A call's phone has been stopped.");
                    if (calls.Any(c => !listed.Contains(c.Owner))) throw new PhoneException(PhoneError.NoSuchCall, "A call's account has been removed.");
                    command(calls.Select(c => (c.Owner.RoutingKey(c), c.Id)).ToList());
                }
                finally
                {
                    foreach (Phone phone in entered) phone.ExitRouting();
                }
            }
        }

        /// <summary>The microphone: signed 16-bit, interleaved (a whole number of frames). Safe from any thread; it waits for no callback and no handler.</summary>
        /// <exception cref="PhoneException">The Core refused.</exception>
        public void PushAudio(ReadOnlySpan<short> samples, int sampleRate, int channels)
        {
            ThrowIfStopped();
            if (channels <= 0) throw new PhoneException(PhoneError.InvalidArgument, $"channels is {channels}");
            if (sampleRate <= 0) throw new PhoneException(PhoneError.InvalidArgument, $"sampleRate is {sampleRate}");
            if (samples.Length % channels != 0) throw new PhoneException(PhoneError.InvalidArgument, $"{samples.Length} samples are not a whole number of frames of {channels} channels");
            _bridge.PushAudio(samples, sampleRate, channels);
        }

        // On the Bridge's callback: straight into the queue that the phone's own callback writes its events to, so the order the Core
        // told them in stays. It waits for nothing. A mode of a phone that is being started waits for the phone's handle to be known
        // (when the handle still names a phone that has stopped, that one's queue is complete and takes nothing).
        private void OnMode(nint key, LegMode mode)
        {
            lock (_modeGate)
            {
                if (_byKey.TryGetValue(key, out ICoreBridge? core) && core.Post(new CoreInput(null, mode))) return;
                _early?.Add((key, mode));
            }
        }

        private void Register(nint key, ICoreBridge core)
        {
            lock (_modeGate)
            {
                _byKey[key] = core;
                foreach ((nint early, LegMode mode) in _early!)
                {
                    if (early == key) core.Post(new CoreInput(null, mode));
                }
            }
        }

        /// <summary>
        /// From the call of this on, nothing is taken from the devices of WindowsAccounts. Their close begins first, each on a thread of its
        /// own and for good. Then every phone is asked to stop at once (those being removed too), also when a device is slow, hangs or
        /// throws. This waits for no device: one may still be closing or starting when it returns (a late start is closed), and one whose driver hangs, or throws as it closes, may stay open until
        /// the process ends. It waits for all the phones, even when one fails, then stops the Bridge (the Core wants it in that order), and ends the streams once the Bridge has
        /// stopped. After a stop that succeeded <see cref="Phones"/> and <see cref="List"/> are empty; when the Bridge refused to stop
        /// they still name the accounts, until a later stop succeeds. A second call waits for
        /// the first and returns its result. When something failed the first failure is thrown
        /// (<see cref="PhoneException"/> when the Bridge refused to stop: the streams stay open and a later call tries the Bridge again).
        /// Only the Bridge is tried again: the failed stop of a phone is final (see <see cref="Phone.StopAsync"/>) and every later call throws it,
        /// also once the Bridge has stopped. This does not wait for such a phone to have told everything; <see cref="Events"/> does before it
        /// ends. The same holds for a phone whose <see cref="RemoveAsync"/> failed earlier, which has reported its failure: a later stop
        /// may succeed while a handler of that phone still blocks, and <see cref="Events"/> ends only after that handler has returned.
        /// No stop or dispose throws for a notice that a context refused (see <see cref="Phone.PropertyChanged"/>).
        /// It waits for the handlers of the other phones: await it in a handler, never block on it there.
        /// </summary>
        public Task StopAsync()
        {
            lock (_gate)
            {
                _stopping = true;
                if (_stop is null or { IsCompleted: true, IsCompletedSuccessfully: false }) // failed or cancelled: again
                {
                    // Named now, not on the thread that begins: a removal may fail meanwhile. Phone.StopAsync is idempotent: the stop
                    // of a removal that is not over is awaited, not repeated.
                    ImmutableArray<Phone> phones = _phones.AddRange(_removing.Where(r => !r.Removal.IsCompleted).Select(r => r.Phone));
                    _stop = Begin(() => StopCoreAsync(phones));
                }
                return _stop;
            }
        }

        public ValueTask DisposeAsync() => new(StopAsync());

        private async Task StopCoreAsync(ImmutableArray<Phone> phones)
        {
            RaiseCallsChanged(); // IsStopping: every device begins to close; the phones are asked without waiting for them
            Exception? first = null;
            foreach (Task stop in phones.Select(p => p.StopAsync()).ToList())
            {
                try
                {
                    await stop.ConfigureAwait(false);
                }
                catch (Exception e)
                {
                    first ??= e;
                }
            }
            try
            {
                await _bridge.StopAsync().ConfigureAwait(false);
                lock (_gate)
                {
                    phones = phones.AddRange(_lingering);
                    if (first is null) // else a later stop gives the phones' failure again
                    {
                        _phones = ImmutableArray<Phone>.Empty;
                        lock (_modeGate) _byKey.Clear();
                    }
                }
                if (first is null) RaiseCallsChanged();
                _speaker.Writer.TryComplete();
                _ = EndEventsAsync(phones); // at once, unless the stop of a phone failed and its loop still runs
            }
            catch (Exception e)
            {
                first ??= e;
            }
            if (first is not null) ExceptionDispatchInfo.Capture(first).Throw();
        }

        // Not awaited by the stop: a handler that holds up a loop may be waiting for the stop.
        private async Task EndEventsAsync(ImmutableArray<Phone> phones)
        {
            foreach (Phone phone in phones) await Task.WhenAny(phone.Loop).ConfigureAwait(false); // a fault of the loop is its stop's to report
            _events.Writer.TryComplete();
        }
    }
}
