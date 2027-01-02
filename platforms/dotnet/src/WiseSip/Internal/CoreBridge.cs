using System.Collections.Concurrent;
using System.Runtime.InteropServices;
using System.Threading.Channels;
using WiseSip.Native;

namespace WiseSip.Internal
{
    /// <summary>
    /// The real Core, over the C ABI. Its callback copies each event into a <see cref="CoreEvent"/> and posts it to a
    /// channel, and does nothing else: it never waits, never calls into the Core, and runs no code of the app (the Core's
    /// callbacks wait for each other, and <c>ws_phone_stop</c>, <c>ws_bridge_stop</c> and <c>ws_call_stats</c> for them).
    /// A <see cref="GCHandle"/> to this object is the context the Core hands back, and is freed once
    /// <c>ws_phone_stop</c> has returned <c>WS_OK</c>, after which no callback arrives.
    /// </summary>
    internal sealed unsafe class CoreBridge : ICoreBridge, IMediaCore, IPhoneKey
    {
        /// <summary>The rate the Core delivers received audio at (the header allows 8000, 16000 and 48000).</summary>
        internal const uint PlaybackRate = 48000;

        private readonly MediaHub _media = new();
        private readonly Channel<CoreInput> _inputs = Channel.CreateUnbounded<CoreInput>(new UnboundedChannelOptions { SingleReader = true });
        private readonly object _gate = new();
        private GCHandle _self;
        private PhoneHandle? _handle;
        private int _inFlight;
        private bool _stopping;
        private Task? _stop;

        private CoreBridge()
        {
        }

        /// <summary>Starts the Core's phone; it registers in the background and the first events follow.</summary>
        /// <exception cref="PhoneException">The Core refused the configuration, or the account asks for encrypted media without TLS (<see cref="PhoneError.Unsupported"/>).</exception>
        public static CoreBridge Start(Account account, nint bridge = 0, uint toneHz = 0)
        {
            if (account.Port is < 0 or > ushort.MaxValue)
            {
                throw new ArgumentOutOfRangeException(nameof(account), account.Port, "The port is 0 to 65535.");
            }
            if (account.MediaEncryption != MediaEncryption.Off && account.Transport != Transport.Tls)
            {
                // The Core would start the phone and fail its registration; it can never work, so it is refused at once.
                throw new PhoneException(PhoneError.Unsupported, "media encryption needs SIP over TLS: set the account's Transport to Transport.Tls");
            }
            using var iceServers = new NativeIceServers(account.IceServers);
            var self = new CoreBridge();
            self._self = GCHandle.Alloc(self);
            nint user = Marshal.StringToCoTaskMemUTF8(account.User);
            nint password = Marshal.StringToCoTaskMemUTF8(account.Password);
            nint domain = Marshal.StringToCoTaskMemUTF8(account.Domain);
            nint proxy = Marshal.StringToCoTaskMemUTF8(account.OutboundProxy);
            nint caFile = Marshal.StringToCoTaskMemUTF8(account.CaFile);
            try
            {
                var config = new WsPhoneConfig
                {
                    struct_size = (uint)sizeof(WsPhoneConfig),
                    transport = (int)account.Transport,
                    user = (byte*)user,
                    password = (byte*)password,
                    domain = (byte*)domain,
                    port = (ushort)account.Port,
                    playback_rate = PlaybackRate,
                    outbound_proxy = (byte*)proxy,
                    ca_file = (byte*)caFile,
                    bridge = (void*)bridge,
                    tone_hz = toneHz,
                    media_encryption = (int)account.MediaEncryption,
                    key_exchange = (int)account.KeyExchange,
                    ice = (int)account.Ice,
                    ice_servers = iceServers.List,
                    ice_server_count = iceServers.Count,
                    network_changes = account.FollowsNetworkChanges ? NativeConstants.WS_NETWORK_CHANGES_ON : NativeConstants.WS_NETWORK_CHANGES_OFF,
                };
                var callbacks = new WsCallbacks
                {
                    struct_size = (uint)sizeof(WsCallbacks),
                    context = (void*)GCHandle.ToIntPtr(self._self),
                    on_event = &OnEvent,
                    on_audio = &OnAudio,
                    on_video = &OnVideo,
                };
                int status = NativeMethods.ws_phone_start(&config, &callbacks, out PhoneHandle handle);
                if (status != NativeConstants.WS_OK)
                {
                    handle.Dispose();
                    throw Refusal(status);
                }
                self._handle = handle;
                return self;
            }
            catch
            {
                self._self.Free();
                throw;
            }
            finally
            {
                Marshal.FreeCoTaskMem(user);
                Marshal.FreeCoTaskMem(password);
                Marshal.FreeCoTaskMem(domain);
                Marshal.FreeCoTaskMem(proxy);
                Marshal.FreeCoTaskMem(caFile);
            }
        }

        public ChannelReader<CoreInput> Queue => _inputs.Reader;

        public bool Post(CoreInput input) => _inputs.Writer.TryWrite(input);

        public MediaHub Media => _media;

        internal bool CallbackContextAlive => _self.IsAllocated;

        /// <summary>The raw <c>WsPhone*</c>: what the Bridge's mode callback names.</summary>
        public nint Key => _handle!.DangerousGetHandle();

        // ---- The callback ----------------------------------------------------------------------------

        [UnmanagedCallersOnly]
        private static void OnEvent(void* context, WsEvent* ev)
        {
            try
            {
                var bridge = (CoreBridge)GCHandle.FromIntPtr((nint)context).Target!;
                bridge.Post(new CoreInput(Copy(ev), null));
            }
            catch
            {
                // An exception must not cross into the Core. Copy and TryWrite do not throw on a well-formed event.
            }
        }

        // The media callbacks run on the Core's media threads. Like OnEvent they copy (the samples) or retain (the picture),
        // post to the call's queue and return: they never wait for the events thread, for the phone's loop or for a reader.

        [UnmanagedCallersOnly]
        private static void OnAudio(void* context, ulong call, short* samples, nuint count, uint sampleRate)
        {
            try
            {
                var bridge = (CoreBridge)GCHandle.FromIntPtr((nint)context).Target!;
                var copy = new short[(int)count];
                new ReadOnlySpan<short>(samples, (int)count).CopyTo(copy);
                bridge._media.For(call).PostAudio(new AudioFrame(copy, (int)sampleRate));
            }
            catch
            {
                // An exception must not cross into the Core.
            }
        }

        [UnmanagedCallersOnly]
        private static void OnVideo(void* context, ulong call, nint frame)
        {
            nint kept = 0;
            try
            {
                var bridge = (CoreBridge)GCHandle.FromIntPtr((nint)context).Target!;
                kept = NativeMethods.ws_frame_retain(frame); // the one copy: the frame of the callback is gone when it returns
                if (kept == 0) return;
                var picture = new VideoFrame(kept, (int)NativeMethods.ws_frame_width(kept), (int)NativeMethods.ws_frame_height(kept));
                kept = 0; // the picture owns it now
                bridge._media.For(call).PostVideo(picture);
            }
            catch
            {
                if (kept != 0) NativeMethods.ws_frame_release(kept);
            }
        }

        private static string Text(byte* text) => Marshal.PtrToStringUTF8((nint)text) ?? string.Empty;

        internal static CoreEvent Copy(WsEvent* ev)
        {
            WsRegistration* r = ev->registration;
            var registration = new Registration((RegistrationState)r->state, r->sip_status == 0 ? null : r->sip_status, (int)r->expires_s, Text(r->reason));
            CallSnapshot? call = null;
            var kind = (CoreEventKind)ev->kind;
            var change = (CoreChange)ev->change;
            if (!Enum.IsDefined(kind))
            {
                // An event of a newer Core: only the registration it carries is read.
                return new CoreEvent(CoreEventKind.Registration, CoreChange.None, registration, null);
            }
            if (ev->call is not null)
            {
                WsCallInfo* c = ev->call;
                var state = (CallState)c->state;
                var direction = (CallDirection)c->direction;
                if (!Enum.IsDefined(state) || !Enum.IsDefined(direction))
                {
                    // Neither has an Unknown: the call of this event is left out and the registration is kept.
                    return new CoreEvent(CoreEventKind.Registration, CoreChange.None, registration, null);
                }
                CallEnd? end = null;
                if (state == CallState.Ended)
                {
                    var endKind = (CallEndKind)c->end;
                    if (!Enum.IsDefined(endKind)) endKind = CallEndKind.Unknown;
                    end = new CallEnd(endKind, c->sip_status == 0 ? null : c->sip_status, Text(c->reason), Text(c->report));
                }
                call = new CallSnapshot(c->id, direction, state, c->video != 0, c->held != 0, c->remote_held != 0,
                    c->answered != 0, end, Text(c->remote), Text(c->sip_call_id));
            }
            return new CoreEvent(kind, change, registration, call, (CoreStream)ev->ice_stream);
        }

        // ---- The commands ----------------------------------------------------------------------------

        private static PhoneException Refusal(int status) =>
            new(status is >= NativeConstants.WS_ERR_INVALID_ARGUMENT and <= NativeConstants.WS_ERR_NOT_MERGED ? (PhoneError)status : PhoneError.Unknown,
                NativeMethods.StatusText(status));

        /// <summary>Counts a command in flight; refused once the stop has begun, so that the stop never overlaps a command.</summary>
        private PhoneHandle Enter()
        {
            lock (_gate)
            {
                if (_stopping) throw Refusal(NativeConstants.WS_ERR_STOPPED);
                _inFlight++;
                return _handle!;
            }
        }

        private void Exit()
        {
            lock (_gate)
            {
                if (--_inFlight == 0 && _stopping) Monitor.PulseAll(_gate);
            }
        }

        private void Run(Func<PhoneHandle, int> command)
        {
            PhoneHandle handle = Enter();
            int status;
            try
            {
                status = command(handle);
            }
            finally
            {
                Exit();
            }
            if (status != NativeConstants.WS_OK) throw Refusal(status);
        }

        public ulong Dial(string target, bool video)
        {
            ulong id = 0;
            Run(h => NativeMethods.ws_phone_dial(h, target, video, out id));
            return id;
        }

        public void Answer(ulong call, bool video) => Run(h => NativeMethods.ws_call_answer(h, call, video));
        public void Decline(ulong call) => Run(h => NativeMethods.ws_call_decline(h, call));
        public void HangUp(ulong call) => Run(h => NativeMethods.ws_call_hang_up(h, call));
        public void Hold(ulong call) => Run(h => NativeMethods.ws_call_resume(h, call));
        public void Resume(ulong call) => Run(h => NativeMethods.ws_call_resume(h, call));
        public void SendDtmf(ulong call, string digits) => Run(h => NativeMethods.ws_call_send_dtmf(h, call, digits));
        public void SetMuted(bool muted) => Run(h => NativeMethods.ws_phone_set_muted(h, muted));
        public void SetCameraEnabled(bool enabled) => Run(h => NativeMethods.ws_phone_set_camera_enabled(h, enabled));
        public void SetInputs(int audio, int video) => Run(h => NativeMethods.ws_phone_set_inputs(h, audio, video));

        public void SetIceServers(IReadOnlyList<IceServer> servers)
        {
            using var native = new NativeIceServers(servers);
            Run(h => NativeMethods.ws_phone_set_ice_servers(h, native.List, native.Count));
        }

        public void NetworkChanged() => Run(h => NativeMethods.ws_phone_network_changed(h));

        public CallStats GetStats(ulong call)
        {
            WsStats stats = default;
            stats.struct_size = (uint)sizeof(WsStats);
            PhoneHandle handle = Enter();
            int status;
            try
            {
                status = NativeMethods.ws_call_stats(handle, call, &stats);
            }
            finally
            {
                Exit();
            }
            if (status != NativeConstants.WS_OK) throw Refusal(status);
            return new CallStats(stats.has_video != 0, TimeSpan.FromMilliseconds(stats.duration_ms), stats.audio_rtp_sent, stats.audio_rtp_received,
                stats.audio_rtp_lost, stats.video_rtp_sent, stats.video_rtp_received, stats.video_frames_encoded, stats.video_frames_decoded,
                stats.video_keyframes_sent, stats.video_pli_sent, stats.video_pli_received, stats.video_bytes_sent);
        }

        // ---- Media input -----------------------------------------------------------------------------

        public void PushAudio(ReadOnlySpan<short> samples, int sampleRate, int channels)
        {
            PhoneHandle handle = Enter();
            int status;
            try
            {
                fixed (short* p = samples)
                {
                    status = NativeMethods.ws_phone_push_audio(handle, p, (nuint)(samples.Length / channels), (uint)sampleRate, (uint)channels);
                }
            }
            finally
            {
                Exit();
            }
            if (status != NativeConstants.WS_OK) throw Refusal(status);
        }

        public void PushVideo(PixelFormat format, int width, int height, int rotation,
            ReadOnlySpan<byte> plane0, int stride0, ReadOnlySpan<byte> plane1, int stride1, ReadOnlySpan<byte> plane2, int stride2)
        {
            PhoneHandle handle = Enter();
            int status;
            try
            {
                fixed (byte* p0 = plane0)
                fixed (byte* p1 = plane1)
                fixed (byte* p2 = plane2)
                {
                    var picture = new WsPicture
                    {
                        struct_size = (uint)sizeof(WsPicture),
                        format = (int)format,
                        width = (uint)width,
                        height = (uint)height,
                        rotation = rotation,
                    };
                    // An unused plane is NULL with stride 0.
                    picture.planes[0] = plane0.IsEmpty ? 0 : (nint)p0;
                    picture.planes[1] = plane1.IsEmpty ? 0 : (nint)p1;
                    picture.planes[2] = plane2.IsEmpty ? 0 : (nint)p2;
                    picture.strides[0] = plane0.IsEmpty ? 0 : (nuint)stride0;
                    picture.strides[1] = plane1.IsEmpty ? 0 : (nuint)stride1;
                    picture.strides[2] = plane2.IsEmpty ? 0 : (nuint)stride2;
                    status = NativeMethods.ws_phone_push_video(handle, &picture);
                }
            }
            finally
            {
                Exit();
            }
            if (status != NativeConstants.WS_OK) throw Refusal(status);
        }

        // ---- Stop ------------------------------------------------------------------------------------

        public Task StopAsync()
        {
            // A thread of its own: ws_phone_stop blocks for as long as the server is silent (about 5 s), and the pool adds threads slowly.
            lock (_gate) return _stop ??= Task.Factory.StartNew(StopCore, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);
        }

        private void StopCore()
        {
            lock (_gate)
            {
                _stopping = true;
                while (_inFlight > 0) Monitor.Wait(_gate); // no command is running on the phone when it is freed
            }
            _handle!.Dispose(); // ws_phone_stop: waits for the phone's callbacks, the stopped event among them, and for an on_mode that names it
            if (_handle.StopStatus != NativeConstants.WS_OK) throw Refusal(_handle.StopStatus); // the callbacks may go on: their context stays
            _self.Free(); // no callback of the phone arrives after ws_phone_stop has returned WS_OK
            _inputs.Writer.TryComplete();
        }
    }

    /// <summary>What a <see cref="CoreBridge"/> has beyond <see cref="ICoreBridge"/>: the media of its calls and the app's feeds (a fake core has none).</summary>
    internal interface IMediaCore
    {
        MediaHub Media { get; }

        /// <summary>Captured audio, interleaved; <c>samples.Length</c> is a whole number of frames of <paramref name="channels"/>.</summary>
        void PushAudio(ReadOnlySpan<short> samples, int sampleRate, int channels);

        /// <summary>One picture; its planes have been checked against the format. An unused plane is empty.</summary>
        void PushVideo(PixelFormat format, int width, int height, int rotation,
            ReadOnlySpan<byte> plane0, int stride0, ReadOnlySpan<byte> plane1, int stride1, ReadOnlySpan<byte> plane2, int stride2);
    }

    /// <summary>The media of every call of a phone by call id.</summary>
    internal sealed class MediaHub
    {
        private readonly ConcurrentDictionary<ulong, CallMedia> _calls = new();
        private volatile bool _closed;

        /// <summary>The media of a call; made by the first to ask, the media callback or the call.</summary>
        public CallMedia For(ulong call)
        {
            CallMedia media = _calls.GetOrAdd(call, static _ => new CallMedia());
            if (_closed) media.Complete();
            return media;
        }

        /// <summary>The phone has stopped: every stream ends.</summary>
        public void CompleteAll()
        {
            _closed = true;
            foreach (CallMedia media in _calls.Values) media.Complete();
        }
    }

    /// <summary>The raw <c>WsPhone*</c> of a phone's Core, which a Bridge's <c>on_mode</c> names and its commands take (a fake core may have none).</summary>
    internal interface IPhoneKey
    {
        nint Key { get; }
    }

    /// <summary>
    /// The Bridge as <see cref="Accounts"/> sees it: the speaker's audio and the legs' modes arrive on the events, the commands throw
    /// <see cref="PhoneException"/> when the Core refuses them. The real one is <see cref="NativeBridgeCore"/>; the tests use a fake.
    /// Both events are raised on the Core's thread and the handlers must return at once.
    /// </summary>
    internal interface IBridgeCore
    {
        /// <summary>A leg changed mode: the key of its phone and the new mode. The handler must not wait, also not for a lock that is held across a call into the Core.</summary>
        event Action<nint, LegMode>? Mode;

        /// <summary>The mixed audio for the speaker: mono, at the given rate. The samples belong to the handler.</summary>
        event Action<ReadOnlyMemory<short>, int>? Audio;

        void PushAudio(ReadOnlySpan<short> samples, int sampleRate, int channels);
        // Each command names the calls it is for; one that is not its phone's current call is refused, and nothing changes.
        void Focus(nint phone, ulong call);
        void Merge(IReadOnlyList<(nint Phone, ulong Call)> calls);
        void Split(nint phone, ulong call);
        void Hold(nint phone, ulong call);

        /// <summary>Stops the Bridge: every phone is stopped before. Idempotent.</summary>
        Task StopAsync();
    }

    /// <summary>
    /// The real Bridge, over the C ABI. Its callbacks forward and return at once. A <see cref="GCHandle"/> to this object is the
    /// context the Core hands back; it is freed after <c>ws_bridge_stop</c> has returned <c>WS_OK</c>, after which no callback arrives.
    /// Each routing command names its call: the Core checks that it is the phone's current one and changes the routing in one step
    /// (<see cref="PhoneError.NoSuchCall"/> otherwise, which does not prove that the call has ended).
    /// </summary>
    internal sealed unsafe class NativeBridgeCore : IBridgeCore
    {
        /// <summary>The rate of the speaker's audio: the package has no device, the app reads 8 kHz frames.</summary>
        internal const uint PlaybackRate = 8000;

        private readonly object _gate = new();
        private GCHandle _self;
        private BridgeHandle? _handle;
        private bool _stopping;
        private int _running; // commands inside the Core: the stop waits for them
        private Task? _stop;

        private NativeBridgeCore()
        {
        }

        public event Action<nint, LegMode>? Mode;
        public event Action<ReadOnlyMemory<short>, int>? Audio;

        internal bool CallbackContextAlive => _self.IsAllocated;

        /// <summary>The raw <c>WsBridge*</c>, for <c>WsPhoneConfig.bridge</c>; valid until <see cref="StopAsync"/>.</summary>
        internal nint Pointer => _handle!.DangerousGetHandle();

        /// <exception cref="PhoneException">The Core refused the configuration.</exception>
        public static NativeBridgeCore Start(uint toneHz)
        {
            var self = new NativeBridgeCore();
            self._self = GCHandle.Alloc(self);
            try
            {
                var config = new WsBridgeConfig { struct_size = (uint)sizeof(WsBridgeConfig), playback_rate = PlaybackRate, tone_hz = toneHz };
                var callbacks = new WsBridgeCallbacks
                {
                    struct_size = (uint)sizeof(WsBridgeCallbacks),
                    context = (void*)GCHandle.ToIntPtr(self._self),
                    on_audio = &OnAudio,
                    on_mode = &OnMode,
                };
                int status = NativeMethods.ws_bridge_start(&config, &callbacks, out BridgeHandle handle);
                if (status != NativeConstants.WS_OK)
                {
                    handle.Dispose();
                    throw Refusal(status);
                }
                self._handle = handle;
                return self;
            }
            catch
            {
                self._self.Free();
                throw;
            }
        }

        [UnmanagedCallersOnly]
        private static void OnAudio(void* context, short* samples, nuint count, uint sampleRate)
        {
            try
            {
                var bridge = (NativeBridgeCore)GCHandle.FromIntPtr((nint)context).Target!;
                var copy = new short[(int)count];
                new ReadOnlySpan<short>(samples, (int)count).CopyTo(copy);
                bridge.Audio?.Invoke(copy, (int)sampleRate);
            }
            catch
            {
                // An exception must not cross into the Core.
            }
        }

        [UnmanagedCallersOnly]
        private static void OnMode(void* context, nint phone, int mode)
        {
            try
            {
                var bridge = (NativeBridgeCore)GCHandle.FromIntPtr((nint)context).Target!;
                if (mode is >= NativeConstants.WS_LEG_IDLE and <= NativeConstants.WS_LEG_MERGED) bridge.Mode?.Invoke(phone, (LegMode)mode);
            }
            catch
            {
                // An exception must not cross into the Core.
            }
        }

        private static PhoneException Refusal(int status) =>
            new(status is >= NativeConstants.WS_ERR_INVALID_ARGUMENT and <= NativeConstants.WS_ERR_NOT_MERGED ? (PhoneError)status : PhoneError.Unknown,
                NativeMethods.StatusText(status));

        private void Run(Func<BridgeHandle, int> command)
        {
            BridgeHandle handle;
            lock (_gate)
            {
                if (_stopping) throw Refusal(NativeConstants.WS_ERR_STOPPED);
                handle = _handle!;
                _running++;
            }
            int status;
            try
            {
                status = command(handle);
            }
            catch (ObjectDisposedException)
            {
                throw Refusal(NativeConstants.WS_ERR_STOPPED);
            }
            finally
            {
                lock (_gate)
                {
                    if (--_running == 0) Monitor.PulseAll(_gate);
                }
            }
            if (status != NativeConstants.WS_OK) throw Refusal(status);
        }

        public void PushAudio(ReadOnlySpan<short> samples, int sampleRate, int channels)
        {
            if (channels <= 0 || sampleRate <= 0) throw Refusal(NativeConstants.WS_ERR_INVALID_ARGUMENT);
            int count = samples.Length;
            fixed (short* p = samples)
            {
                short* q = p;
                Run(h => NativeMethods.ws_bridge_push_audio(h, q, (nuint)(count / channels), (uint)sampleRate, (uint)channels));
            }
        }

        public void Focus(nint phone, ulong call) => Run(h => NativeMethods.ws_bridge_focus_call(h, phone, call));
        public void Split(nint phone, ulong call) => Run(h => NativeMethods.ws_bridge_split_call(h, phone, call));
        public void Hold(nint phone, ulong call) => Run(h => NativeMethods.ws_bridge_hold_call(h, phone, call));

        public void Merge(IReadOnlyList<(nint Phone, ulong Call)> calls)
        {
            nint[] phones = calls.Select(c => c.Phone).ToArray();
            ulong[] ids = calls.Select(c => c.Call).ToArray();
            fixed (nint* p = phones)
            fixed (ulong* i = ids)
            {
                nint* keys = p;
                ulong* named = i;
                Run(h => NativeMethods.ws_bridge_merge_calls(h, keys, named, (nuint)phones.Length));
            }
        }

        /// <summary>
        /// <c>ws_bridge_stop</c>. A refusal (<see cref="PhoneError.WrongState"/> while a phone still runs on the Bridge) throws, leaves the
        /// Bridge running and keeps the callback context alive, so a later call can succeed; once it has succeeded the context is
        /// freed and later calls return at once.
        /// </summary>
        public Task StopAsync()
        {
            lock (_gate)
            {
                _stopping = true;
                if (_stop is null || _stop.IsFaulted) _stop = Task.Run(StopNative);
                return _stop;
            }
        }

        private void StopNative()
        {
            lock (_gate)
            {
                while (_running > 0) Monitor.Wait(_gate); // a command that began before the stop finishes first
            }
            int status = NativeMethods.ws_bridge_stop(_handle!.DangerousGetHandle()); // waits for the Bridge's on_audio; with no phone left no on_mode runs
            if (status != NativeConstants.WS_OK)
            {
                lock (_gate) _stopping = false; // the Bridge still runs: its commands work, and the callback context stays valid
                throw Refusal(status);
            }
            _handle.SetHandleAsInvalid(); // stopped: the handle must not stop it again
            _self.Free(); // no callback arrives after ws_bridge_stop has returned WS_OK
        }
    }
}
