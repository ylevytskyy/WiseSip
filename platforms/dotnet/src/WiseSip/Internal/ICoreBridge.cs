using System.Threading.Channels;

namespace WiseSip.Internal
{
    internal enum CoreEventKind
    {
        Registration = 1,
        Call = 2,
        Stopped = 3,
    }

    /// <summary>What a call event reports (the header's WS_CHANGE_*); <see cref="None"/> for the other kinds.</summary>
    internal enum CoreChange
    {
        None = 0,
        Created = 1,
        Ringing = 2,
        Answered = 3,
        Held = 4,
        Resumed = 5,
        RemoteHeld = 6,
        RemoteResumed = 7,
        HoldFailed = 8,
        Ended = 9,
        IceInterrupted = 10,
        IceFailed = 11,
        IceRestored = 12,
    }

    /// <summary>The stream that an Ice* change is about (the header's WS_STREAM_*); <see cref="None"/> for every other event.</summary>
    internal enum CoreStream
    {
        None = 0,
        Audio = 1,
        Video = 2,
    }

    /// <summary>A call as the Core said it is now, copied out of the callback.</summary>
    internal sealed record CallSnapshot(
        ulong Id,
        CallDirection Direction,
        CallState State,
        bool Video,
        bool Held,
        bool RemoteHeld,
        bool Answered,
        CallEnd? End,
        string Remote,
        string SipCallId);

    /// <summary>One event of the Core, copied out of the callback: the registration as it is now and, for a call event, the call.</summary>
    internal sealed record CoreEvent(CoreEventKind Kind, CoreChange Change, Registration Registration, CallSnapshot? Call, CoreStream Stream = CoreStream.None);

    /// <summary>
    /// What a phone's loop applies: an event of the Core, or a mode the Bridge gave the phone's leg; neither (<see cref="End"/>) when
    /// the Core's stop has failed and nothing that comes later is to be applied.
    /// </summary>
    internal readonly record struct CoreInput(CoreEvent? Event, LegMode? Mode)
    {
        public static CoreInput End => default;
    }

    /// <summary>
    /// The Core as a <see cref="Phone"/> sees it: its events in order, and its commands, each of which throws
    /// <see cref="PhoneException"/> when the Core refuses it. The real one is <see cref="CoreBridge"/>; the tests use a fake.
    /// </summary>
    internal interface ICoreBridge
    {
        /// <summary>
        /// Every event, and what <see cref="Post"/> was given, in one queue and in the order they came: the Core tells a mode after the
        /// events it belongs to, on another thread, and both callbacks write here themselves, so that order is kept. Completes after the
        /// stopped event, when <see cref="StopAsync"/> has finished.
        /// </summary>
        ChannelReader<CoreInput> Queue { get; }

        /// <summary>Adds to <see cref="Queue"/>; false when it is complete. It never waits: a callback of the Bridge calls it.</summary>
        bool Post(CoreInput input);

        /// <summary>Starts a call and returns its id. The call's created event may have been posted before this returns.</summary>
        ulong Dial(string target, bool video);

        void Answer(ulong call, bool video);
        void Decline(ulong call);
        void HangUp(ulong call);
        void Hold(ulong call);
        void Resume(ulong call);
        void SendDtmf(ulong call, string digits);

        /// <summary>The counters of an answered call. May wait a few milliseconds: not for a thread that must not block.</summary>
        CallStats GetStats(ulong call);

        void SetMuted(bool muted);
        void SetCameraEnabled(bool enabled);

        /// <summary>What the next call sends: audio 0 feed, 1 tone, 2 silence; video 0 feed, 1 synthetic camera.</summary>
        void SetInputs(int audio, int video);

        /// <summary>Replaces the servers for the calls that begin from now on; a list that is refused changes nothing.</summary>
        void SetIceServers(IReadOnlyList<IceServer> servers);

        /// <summary>The device is on another network: the phone goes on from there.</summary>
        void NetworkChanged();

        /// <summary>Ends any call, unregisters and waits for the stopped event; the commands are refused with <see cref="PhoneError.Stopped"/> meanwhile and afterwards. Idempotent.</summary>
        Task StopAsync();
    }
}
