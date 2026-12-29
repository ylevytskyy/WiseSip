using System.ComponentModel;
using System.Threading.Channels;

namespace WiseSip
{
    /// <summary>One call. Its properties change when the phone's loop applies an event of the Core; <see cref="PropertyChanged"/> says which.</summary>
    public sealed class Call : INotifyPropertyChanged
    {
        private sealed record Data(CallState State, CallEnd? End, bool Video, bool Held, bool RemoteHeld, string SipCallId, LegMode Mode, MediaPath AudioPath, MediaPath VideoPath);

        private readonly Phone _phone;
        private readonly Internal.CallMedia _media;
        private Data _data;
        private readonly TaskCompletionSource _connected = new(TaskCreationOptions.RunContinuationsAsynchronously);
        private readonly TaskCompletionSource<CallEnd> _ended = new(TaskCreationOptions.RunContinuationsAsynchronously);

        internal Call(Phone phone, Internal.CallSnapshot initial)
        {
            _phone = phone;
            _media = phone.MediaFor(initial.Id);
            Id = initial.Id;
            Direction = initial.Direction;
            Remote = initial.Remote;
            _data = _staged = Read(initial, LegMode.Idle);
            // A failed WaitConnectedAsync that nobody awaits is not an unobserved exception.
            _connected.Task.ContinueWith(static t => _ = t.Exception, CancellationToken.None, TaskContinuationOptions.OnlyOnFaulted | TaskContinuationOptions.ExecuteSynchronously, TaskScheduler.Default);
            _ended.Task.ContinueWith(static t => _ = t.Exception, CancellationToken.None, TaskContinuationOptions.OnlyOnFaulted | TaskContinuationOptions.ExecuteSynchronously, TaskScheduler.Default); // likewise
        }

        /// <summary>
        /// Raised for each property that changed, where <see cref="Phone.PropertyChanged"/> is; the ended <see cref="State"/> is a call's last notice.
        /// Do not block in a handler: await instead (see <see cref="Phone.PropertyChanged"/>).
        /// </summary>
        public event PropertyChangedEventHandler? PropertyChanged;

        internal PropertyChangedEventHandler? PropertyChangedHandler => PropertyChanged;

        /// <summary>Set under the phone's lock: the call is in <see cref="Phone.Calls"/>.</summary>
        internal bool Listed { get; set; }

        /// <summary>The account of the phone this call belongs to; null for a phone on a fake Core.</summary>
        public Account? Account => _phone.Account;

        internal Phone Owner => _phone;

        /// <summary>The leg's mode in the Bridge of an <see cref="Accounts"/>; <see cref="LegMode.Idle"/> for a phone of its own.</summary>
        public LegMode Mode => Volatile.Read(ref _data).Mode;

        /// <summary>Takes a mode (the phone's lock is held); true when it changed. Like the state, readers see it when Settle publishes it, both at once.</summary>
        internal bool SetMode(LegMode mode)
        {
            if (_staged.Mode == mode) return false;
            _staged = _staged with { Mode = mode };
            return true;
        }

        public ulong Id { get; }
        public CallDirection Direction { get; }
        public string Remote { get; }
        public string SipCallId => Volatile.Read(ref _data).SipCallId;
        public CallState State => Volatile.Read(ref _data).State;
        public CallEnd? End => Volatile.Read(ref _data).End;
        public bool HasVideo => Volatile.Read(ref _data).Video;
        public bool IsOnHold => Volatile.Read(ref _data).Held;
        public bool IsRemoteOnHold => Volatile.Read(ref _data).RemoteHeld;

        /// <summary>The way of the audio through the network; it says something only in a call with ICE.</summary>
        public MediaPath AudioPath => Volatile.Read(ref _data).AudioPath;

        /// <summary>The same for the video.</summary>
        public MediaPath VideoPath => Volatile.Read(ref _data).VideoPath;

        private static Data Read(Internal.CallSnapshot s, LegMode mode) => new(s.State, s.End, s.Video, s.Held, s.RemoteHeld, s.SipCallId, mode, MediaPath.Normal, MediaPath.Normal);

        /// <summary>Takes the snapshot (called by the phone's loop only, under its lock) and returns the names of the properties that changed.</summary>
        internal IReadOnlyList<string> Apply(Internal.CallSnapshot snapshot, Internal.CoreChange change, Internal.CoreStream stream)
        {
            Data old = _staged;
            // No snapshot says how the ways are: each stays as it was until a change names its stream.
            Data now = Read(snapshot, old.Mode) with
            {
                AudioPath = stream == Internal.CoreStream.Audio ? PathAfter(change, old.AudioPath) : old.AudioPath,
                VideoPath = stream == Internal.CoreStream.Video ? PathAfter(change, old.VideoPath) : old.VideoPath,
            };
            var names = new List<string>(3);
            if (now.State != old.State) names.Add(nameof(State));
            if (now.End != old.End) names.Add(nameof(End));
            if (now.Video != old.Video) names.Add(nameof(HasVideo));
            if (now.Held != old.Held) names.Add(nameof(IsOnHold));
            if (now.RemoteHeld != old.RemoteHeld) names.Add(nameof(IsRemoteOnHold));
            if (now.SipCallId != old.SipCallId) names.Add(nameof(SipCallId));
            if (now.AudioPath != old.AudioPath) names.Add(nameof(AudioPath));
            if (now.VideoPath != old.VideoPath) names.Add(nameof(VideoPath));
            _staged = now; // visible to readers only when Settle publishes it, after the phone's model
            _answered |= snapshot.Answered;
            return names;
        }

        private static MediaPath PathAfter(Internal.CoreChange change, MediaPath was) => change switch
        {
            Internal.CoreChange.IceInterrupted => MediaPath.Interrupted,
            Internal.CoreChange.IceFailed => MediaPath.Failed,
            Internal.CoreChange.IceRestored => MediaPath.Normal,
            _ => was,
        };

        private bool _answered;
        private Data _staged; // the state last applied by the loop; _data is what readers see, and trails it until Settle
        internal CallState StagedState => _staged.State;

        /// <summary>
        /// Publishes the state last applied to the readers of State, End, Mode and the flags, closes the media of an ended call, and last
        /// completes WaitConnectedAsync and WaitEndedAsync. The phone calls it after it has published its own model, so that whoever sees
        /// the new state or wakes up sees ActiveCall, IncomingCall and Calls already updated.
        /// </summary>
        internal void Settle()
        {
            Data now = _staged;
            Volatile.Write(ref _data, now);
            if (now.State == CallState.Ended) _media.Complete();
            if (_answered || now.State == CallState.Active) _connected.TrySetResult();
            if (now.State == CallState.Ended)
            {
                CallEnd end = now.End ?? new CallEnd(CallEndKind.Unknown);
                _connected.TrySetException(new CallFailedException(end)); // no effect when the call was answered
                _ended.TrySetResult(end);
            }
        }

        /// <summary>
        /// The phone is over: a wait that has not completed fails instead of waiting for ever (no effect on a call that has ended, whose
        /// waits have completed). The state stays what the Core last said: no end is made up.
        /// </summary>
        internal void Abandon()
        {
            if (_ended.Task.IsCompleted) return;
            var over = new PhoneException(PhoneError.Stopped, "The phone is over and the Core did not tell how the call ended.");
            _connected.TrySetException(over); // no effect when the call was answered
            _ended.TrySetException(over);
        }

        // The commands go to the Core at once and throw PhoneException when it refuses them. What they change is
        // told by the Core's next event, not by the command's return.

        /// <summary>Answers a call that rings here.</summary>
        public void Answer(bool video = true) => _phone.Core.Answer(Id, video);

        /// <summary>Refuses a call that rings here.</summary>
        public void Decline() => _phone.Core.Decline(Id);

        /// <summary>Ends the call whatever its state: cancels, declines or hangs up.</summary>
        public void HangUp() => _phone.Core.HangUp(Id);

        internal void HangUpQuietly()
        {
            try { HangUp(); }
            catch (PhoneException) { } // the call is over already, or the phone has stopped
        }

        public void Hold() => _phone.Core.Hold(Id);
        public void Resume() => _phone.Core.Resume(Id);

        /// <summary>Sends DTMF digits (0-9 * # A-D) of an active call.</summary>
        public void SendDtmf(string digits) => _phone.Core.SendDtmf(Id, digits);

        /// <summary>The counters of an answered call; null when the Core has none (the call is not active, or the phone has stopped).</summary>
        public Task<CallStats?> GetStatsAsync() => Task.Run(() =>
        {
            try { return (CallStats?)_phone.Core.GetStats(Id); }
            catch (PhoneException) { return null; }
        });

        /// <summary>Completes when the call is answered (also when it was answered and has ended since).</summary>
        /// <exception cref="CallFailedException">The call ended before it was answered.</exception>
        /// <exception cref="PhoneException"><see cref="PhoneError.Stopped"/>: the phone was over before the Core told of an answer or an end (see <see cref="Phone.StopAsync"/>).</exception>
        /// <exception cref="OperationCanceledException"><paramref name="ct"/> was cancelled; the call goes on.</exception>
        public Task WaitConnectedAsync(CancellationToken ct = default) => _connected.Task.WaitAsync(ct);

        /// <summary>
        /// The pictures the far end sends, newest wins: a picture nobody has taken is disposed when the next arrives. The reader
        /// disposes each one it takes. Completes when the call ends (a picture not taken by then is disposed). Readers share the
        /// stream: a picture goes to one of them.
        /// </summary>
        public IAsyncEnumerable<VideoFrame> VideoFrames => _media.Video;

        /// <summary>
        /// The audio the far end sends, 20 ms a frame. At most 50 frames are kept: the oldest is dropped when a new one arrives
        /// and the reader is behind, and <see cref="AudioFramesDropped"/> counts them. Completes when the call ends, after the
        /// frames that were kept.
        /// </summary>
        public IAsyncEnumerable<AudioFrame> AudioFrames => _media.Audio;

        /// <summary>How many audio frames were dropped because nobody read them in time.</summary>
        public long AudioFramesDropped => _media.AudioDropped;

        /// <summary>Completes with how the call ended, now or later.</summary>
        /// <exception cref="PhoneException"><see cref="PhoneError.Stopped"/>: the phone was over before the Core told of the end (see <see cref="Phone.StopAsync"/>).</exception>
        public Task<CallEnd> WaitEndedAsync(CancellationToken ct = default) => _ended.Task.WaitAsync(ct);
    }
}

namespace WiseSip.Internal
{
    /// <summary>
    /// The media of one call, between the Core's media threads (which post) and the app's readers. Posting never waits: a
    /// full queue drops its oldest item. It is made by whichever comes first, the first media of the call or the call's
    /// object (the Core may deliver media before the event that creates the call has been applied).
    /// </summary>
    internal sealed class CallMedia
    {
        public const int AudioCapacity = 50;

        private readonly Channel<VideoFrame> _video = Channel.CreateBounded<VideoFrame>(
            new BoundedChannelOptions(1) { FullMode = BoundedChannelFullMode.DropOldest }, static dropped => dropped.Dispose());
        private readonly Channel<AudioFrame> _audio;
        private long _audioDropped;

        public CallMedia()
        {
            _audio = Channel.CreateBounded<AudioFrame>(
                new BoundedChannelOptions(AudioCapacity) { FullMode = BoundedChannelFullMode.DropOldest },
                _ => Interlocked.Increment(ref _audioDropped));
        }

        public IAsyncEnumerable<VideoFrame> Video => _video.Reader.ReadAllAsync();

        public IAsyncEnumerable<AudioFrame> Audio => _audio.Reader.ReadAllAsync();

        public long AudioDropped => Interlocked.Read(ref _audioDropped);

        /// <summary>Takes the frame (the call owns it from here); a frame that comes after the end is disposed.</summary>
        public void PostVideo(VideoFrame frame)
        {
            if (!_video.Writer.TryWrite(frame)) frame.Dispose();
        }

        public void PostAudio(AudioFrame frame) => _audio.Writer.TryWrite(frame);

        /// <summary>The call is over: the readers' streams end, and a picture nobody took is disposed.</summary>
        public void Complete()
        {
            _video.Writer.TryComplete();
            _audio.Writer.TryComplete();
            while (_video.Reader.TryRead(out VideoFrame? frame)) frame.Dispose();
        }
    }
}

