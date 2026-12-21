namespace Demo.Core.Phone;

public sealed record Account(string User, string Password, string Domain, int Port, Transport Transport, string? OutboundProxy)
{
    private bool PrintMembers(System.Text.StringBuilder b)
    {
        b.Append($"User = {User}, Password = ***, Domain = {Domain}, Port = {Port}, Transport = {Transport}, OutboundProxy = {OutboundProxy}");
        return true;
    }
}

public static class PhoneTypes
{
    public static string PhoneIdOf(string user, string domain) => user + "@" + domain;
}

public enum MediaMode { Automatic, Synthetic }

public sealed record AccountsOptions(MediaMode Media);

public enum PhoneError
{
    InvalidArgument, Stopped, NotRegistered, Busy, NoSuchCall, WrongState, Unsupported, InCallback, Merged, NotMerged, AbiMismatch,
}

public sealed class PhoneException : Exception
{
    public PhoneError Error { get; }

    public PhoneException(PhoneError error) : base("The Core refused the command: " + error.TsName()) => Error = error;
}

public enum CallEndKind
{
    LocalHangup, RemoteHangup, Declined, Busy, NotFound, Rejected, NoAnswer, Cancelled, Missed,
    LocalDeclined, Network, Media, InvalidTarget, MediaTimeout, SessionExpired, NoAck,
    RegistrationLost, PhoneStopped, Unknown,
}

public sealed record CallEnd(CallEndKind Kind, int? SipStatus, string Reason, string Report);

public abstract record Registration
{
    public sealed record Registering : Registration;
    public sealed record Registered(int Expires) : Registration;
    public sealed record Failed(int? Status, string Reason) : Registration;
    public sealed record Lost(string Reason) : Registration;
    public sealed record Stopped : Registration;
}

public enum CallState { Calling, Ringing, Incoming, Active, Ended }

public sealed record CallInfo(
    string Id, string Account, Direction Direction, string Remote, string SipCallId, CallState State, CallEnd? End,
    bool HasVideo, bool IsOnHold, bool IsRemoteOnHold, CallMode Mode);

public sealed record CallStats(
    bool HasVideo, double DurationMs, long AudioRtpSent, long AudioRtpReceived, long AudioRtpLost,
    long VideoRtpSent, long VideoRtpReceived, long VideoFramesEncoded, long VideoFramesDecoded,
    long VideoKeyframesSent, long VideoPliSent, long VideoPliReceived, long VideoBytesSent);

public abstract record PhoneEvent
{
    public sealed record RegistrationEvent(string Account, Registration Registration) : PhoneEvent;
    public sealed record IncomingEvent(string Account, CallInfo Call) : PhoneEvent;
    public sealed record CallEvent(string Account, CallInfo Call) : PhoneEvent;
    public sealed record ModeEvent(string Account, string Call, CallMode Mode) : PhoneEvent;
}

public interface IWiseSipPhone
{
    Task CreateAccounts(AccountsOptions options);
    Task<PhoneError?> Stop();
    Task<IReadOnlyList<Account>> List();
    Task<IReadOnlyList<CallInfo>> Calls();
    Task<string> Add(Account account);
    Task Remove(string phone);
    Task<string> StartCall(string phone, string target, bool video);
    Task Answer(string call, bool video);
    Task Decline(string call);
    Task HangUp(string call);
    Task Hold(string call);
    Task Resume(string call);
    Task SendDtmf(string call, string digits);
    Task Merge(IReadOnlyList<string> calls);
    Task Split(string call);
    Task Focus(string call);
    Task SetMuted(string phone, bool muted);
    Task SetCameraEnabled(string phone, bool enabled);
    Task<CallStats?> Stats(string call);
    Action Subscribe(Action<PhoneEvent> listener);
}
