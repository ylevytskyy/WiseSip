namespace Demo.Core.Kit;

/// <summary>Why an answered call ended.</summary>
public enum EndReason { LocalHangUp, RemoteHangUp, Other }

/// <summary>
/// What happened to the phone or to a call, as the sample's status, history and event log tell it. The app builds
/// these from what the phone reports; they are not the SDK's.
/// </summary>
public abstract record PhoneEvent
{
    private PhoneEvent() { }

    public sealed record Registered(int Expires) : PhoneEvent;
    public sealed record RegistrationFailed(int? Status, string Reason) : PhoneEvent;
    public sealed record RegistrationLost(string Reason) : PhoneEvent;
    public sealed record Calling(string Target, bool Video) : PhoneEvent;
    public sealed record Ringing : PhoneEvent;
    public sealed record Incoming(string From, bool Video) : PhoneEvent;
    public sealed record Answered(bool Video) : PhoneEvent;
    public sealed record Held : PhoneEvent;
    public sealed record Resumed : PhoneEvent;
    public sealed record RemoteHold : PhoneEvent;
    public sealed record RemoteResume : PhoneEvent;
    public sealed record HoldFailed(int Status) : PhoneEvent;
    public sealed record Cancelled(string From) : PhoneEvent;
    public sealed record Failed(int? Status, string Reason) : PhoneEvent;
    public sealed record Ended(EndReason Reason, string Report) : PhoneEvent;
    public sealed record Stopped : PhoneEvent;

    /// <summary>Swift's <c>kind</c> payload is Code.</summary>
    public sealed record Unknown(int Code, int Status, string Text) : PhoneEvent;
}
