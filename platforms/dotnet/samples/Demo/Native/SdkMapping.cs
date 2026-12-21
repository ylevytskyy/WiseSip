using Demo.Core;
using Demo.Core.Phone;
using Sdk = WiseSip;

namespace Demo.Native;

/// <summary>Pure mapping between the SDK's types and the model's. Never prints an account: no method formats, logs or throws with one.</summary>
internal static class SdkMapping
{
    public static Sdk.Account ToSdk(Account a) =>
        new(a.User, a.Password, a.Domain, a.Port, a.Transport == Transport.Tcp ? Sdk.Transport.Tcp : Sdk.Transport.Udp, a.OutboundProxy);

    public static Account FromSdk(Sdk.Account a) =>
        new(a.User, a.Password, a.Domain, a.Port, a.Transport == Sdk.Transport.Tcp ? Transport.Tcp : Transport.Udp, a.OutboundProxy);

    public static string PhoneKey(Sdk.Account a) => PhoneTypes.PhoneIdOf(a.User, a.Domain);

    public static Registration Registration(Sdk.Registration r) => r.State switch
    {
        Sdk.RegistrationState.Registering => new Registration.Registering(),
        Sdk.RegistrationState.Registered => new Registration.Registered(r.ExpiresSeconds),
        Sdk.RegistrationState.Failed => new Registration.Failed(r.SipStatus, r.Reason),
        Sdk.RegistrationState.Lost => new Registration.Lost(r.Reason),
        Sdk.RegistrationState.Stopped => new Registration.Stopped(),
        _ => new Registration.Failed(r.SipStatus, r.Reason),
    };

    public static CallState State(Sdk.CallState s) => s switch
    {
        Sdk.CallState.Calling => CallState.Calling,
        Sdk.CallState.Ringing => CallState.Ringing,
        Sdk.CallState.Incoming => CallState.Incoming,
        Sdk.CallState.Active => CallState.Active,
        Sdk.CallState.Ended => CallState.Ended,
        _ => throw new ArgumentOutOfRangeException(nameof(s)),
    };

    public static CallEndKind EndKind(Sdk.CallEndKind k) => k switch
    {
        Sdk.CallEndKind.LocalHangup => CallEndKind.LocalHangup,
        Sdk.CallEndKind.RemoteHangup => CallEndKind.RemoteHangup,
        Sdk.CallEndKind.Declined => CallEndKind.Declined,
        Sdk.CallEndKind.Busy => CallEndKind.Busy,
        Sdk.CallEndKind.NotFound => CallEndKind.NotFound,
        Sdk.CallEndKind.Rejected => CallEndKind.Rejected,
        Sdk.CallEndKind.NoAnswer => CallEndKind.NoAnswer,
        Sdk.CallEndKind.Cancelled => CallEndKind.Cancelled,
        Sdk.CallEndKind.Missed => CallEndKind.Missed,
        Sdk.CallEndKind.LocalDeclined => CallEndKind.LocalDeclined,
        Sdk.CallEndKind.Network => CallEndKind.Network,
        Sdk.CallEndKind.Media => CallEndKind.Media,
        Sdk.CallEndKind.InvalidTarget => CallEndKind.InvalidTarget,
        Sdk.CallEndKind.MediaTimeout => CallEndKind.MediaTimeout,
        Sdk.CallEndKind.SessionExpired => CallEndKind.SessionExpired,
        Sdk.CallEndKind.NoAck => CallEndKind.NoAck,
        Sdk.CallEndKind.RegistrationLost => CallEndKind.RegistrationLost,
        Sdk.CallEndKind.PhoneStopped => CallEndKind.PhoneStopped,
        _ => CallEndKind.Unknown,
    };

    public static CallEnd End(Sdk.CallEnd e) => new(EndKind(e.Kind), e.SipStatus, e.Reason, e.Report);

    public static Direction Direction(Sdk.CallDirection d) => d == Sdk.CallDirection.Incoming ? Core.Direction.Incoming : Core.Direction.Outgoing;

    public static CallMode Mode(Sdk.LegMode m) => m switch
    {
        Sdk.LegMode.Idle => CallMode.Idle,
        Sdk.LegMode.Held => CallMode.Held,
        Sdk.LegMode.Private => CallMode.Private,
        Sdk.LegMode.Merged => CallMode.Merged,
        _ => throw new ArgumentOutOfRangeException(nameof(m)),
    };

    public static PhoneError Error(Sdk.PhoneError e) => e switch
    {
        Sdk.PhoneError.InvalidArgument => PhoneError.InvalidArgument,
        Sdk.PhoneError.Stopped => PhoneError.Stopped,
        Sdk.PhoneError.NotRegistered => PhoneError.NotRegistered,
        Sdk.PhoneError.Busy => PhoneError.Busy,
        Sdk.PhoneError.NoSuchCall => PhoneError.NoSuchCall,
        Sdk.PhoneError.WrongState => PhoneError.WrongState,
        Sdk.PhoneError.Unsupported => PhoneError.Unsupported,
        Sdk.PhoneError.InCallback => PhoneError.InCallback,
        Sdk.PhoneError.Merged => PhoneError.Merged,
        Sdk.PhoneError.NotMerged => PhoneError.NotMerged,
        _ => PhoneError.Unsupported, // Unknown: a refusal a newer Core reports; the model has no member for it
    };

    public static Sdk.PhoneError ToSdk(PhoneError e) => e switch
    {
        PhoneError.InvalidArgument => Sdk.PhoneError.InvalidArgument,
        PhoneError.Stopped => Sdk.PhoneError.Stopped,
        PhoneError.NotRegistered => Sdk.PhoneError.NotRegistered,
        PhoneError.Busy => Sdk.PhoneError.Busy,
        PhoneError.NoSuchCall => Sdk.PhoneError.NoSuchCall,
        PhoneError.WrongState => Sdk.PhoneError.WrongState,
        PhoneError.Unsupported => Sdk.PhoneError.Unsupported,
        PhoneError.InCallback => Sdk.PhoneError.InCallback,
        PhoneError.Merged => Sdk.PhoneError.Merged,
        PhoneError.NotMerged => Sdk.PhoneError.NotMerged,
        _ => Sdk.PhoneError.Unknown, // AbiMismatch: the SDK reports a library that did not load as an exception of another type
    };

    public static CallStats Stats(Sdk.CallStats s) => new(
        s.HasVideo, s.Duration.TotalMilliseconds, (long)s.AudioRtpSent, (long)s.AudioRtpReceived, (long)s.AudioRtpLost,
        (long)s.VideoRtpSent, (long)s.VideoRtpReceived, (long)s.VideoFramesEncoded, (long)s.VideoFramesDecoded,
        (long)s.VideoKeyframesSent, (long)s.VideoPliSent, (long)s.VideoPliReceived, (long)s.VideoBytesSent);

    public static string CallId(string phoneKey, ulong sdkId) => phoneKey + "#" + sdkId;

    public static CallInfo Info(string phoneKey, Sdk.Call call) => new(
        CallId(phoneKey, call.Id), phoneKey, Direction(call.Direction), call.Remote, call.SipCallId, State(call.State),
        call.End is { } end ? End(end) : null, call.HasVideo, call.IsOnHold, call.IsRemoteOnHold, Mode(call.Mode));

    public static PhoneEvent? Event(Sdk.AccountEvent ev)
    {
        var key = PhoneKey(ev.Account);
        return ev.Kind switch
        {
            Sdk.AccountEventKind.Registration when ev.Registration is { } r => new PhoneEvent.RegistrationEvent(key, Registration(r)),
            Sdk.AccountEventKind.Incoming when ev.Call is { } c => new PhoneEvent.IncomingEvent(key, Info(key, c)),
            Sdk.AccountEventKind.Call when ev.Call is { } c => new PhoneEvent.CallEvent(key, Info(key, c)),
            Sdk.AccountEventKind.Mode when ev.Call is { } c && ev.Mode is { } m => new PhoneEvent.ModeEvent(key, CallId(key, c.Id), Mode(m)),
            _ => null,
        };
    }
}
