using System.Globalization;

namespace Demo.Core.Kit;

/// <summary>Ported from the Swift PhoneStatus.swift.</summary>
public abstract record RegistrationState
{
    private RegistrationState() { }

    public sealed record Idle : RegistrationState;
    public sealed record Registering : RegistrationState;
    public sealed record Registered(int Expires) : RegistrationState;
    public sealed record Failed(string Reason) : RegistrationState;
}

public abstract record CallState
{
    private CallState() { }

    public sealed record Idle : CallState;
    public sealed record Dialing(string Target) : CallState;
    public sealed record RingingOut : CallState;
    public sealed record Incoming(string From, bool Video) : CallState;
    public sealed record Active(bool Video, bool Held, bool RemoteHeld) : CallState;
}

/// <summary>
/// What the UI shows about the registration and the call, reduced from PhoneEvents. A mutable class stands for the
/// Swift struct; Copy() is its value copy.
/// </summary>
public sealed class PhoneStatus
{
    public RegistrationState Registration { get; set; } = new RegistrationState.Idle();
    public CallState Call { get; set; } = new CallState.Idle();

    /// <summary>One line on why the last call ended; cleared when the next call starts.</summary>
    public string? LastEnded { get; set; }

    private static string WithStatus(string reason, int? status) =>
        status is { } s ? $"{reason} ({s.ToString(CultureInfo.InvariantCulture)})" : reason;

    public PhoneStatus Copy() => new() { Registration = Registration, Call = Call, LastEnded = LastEnded };

    public void Apply(PhoneEvent e)
    {
        switch (e)
        {
            case PhoneEvent.Registered ev:
                Registration = new RegistrationState.Registered(ev.Expires);
                break;
            case PhoneEvent.RegistrationFailed ev:
                Registration = new RegistrationState.Failed(WithStatus(ev.Reason, ev.Status));
                break;
            case PhoneEvent.RegistrationLost ev:
                Registration = new RegistrationState.Failed(ev.Reason);
                break;
            case PhoneEvent.Stopped:
                if (Registration is not RegistrationState.Failed) Registration = new RegistrationState.Idle();
                Call = new CallState.Idle();
                break;
            case PhoneEvent.Calling ev:
                Call = new CallState.Dialing(ev.Target);
                LastEnded = null;
                break;
            case PhoneEvent.Ringing:
                if (Call is CallState.Dialing) Call = new CallState.RingingOut();
                break;
            case PhoneEvent.Incoming ev:
                Call = new CallState.Incoming(ev.From, ev.Video);
                LastEnded = null;
                break;
            case PhoneEvent.Answered ev:
                Call = new CallState.Active(ev.Video, false, false);
                break;
            case PhoneEvent.Held:
                if (Call is CallState.Active a1) Call = a1 with { Held = true };
                break;
            case PhoneEvent.Resumed:
                if (Call is CallState.Active a2) Call = a2 with { Held = false };
                break;
            case PhoneEvent.RemoteHold:
                if (Call is CallState.Active a3) Call = a3 with { RemoteHeld = true };
                break;
            case PhoneEvent.RemoteResume:
                if (Call is CallState.Active a4) Call = a4 with { RemoteHeld = false };
                break;
            case PhoneEvent.HoldFailed:
            case PhoneEvent.Unknown:
                break;
            case PhoneEvent.Cancelled ev:
                Call = new CallState.Idle();
                LastEnded = $"Missed call from {ev.From}";
                break;
            case PhoneEvent.Failed ev:
                Call = new CallState.Idle();
                LastEnded = "Call failed: " + WithStatus(ev.Reason, ev.Status);
                break;
            case PhoneEvent.Ended ev:
                Call = new CallState.Idle();
                LastEnded = ev.Reason switch
                {
                    EndReason.LocalHangUp => $"Call ended: you hung up ({ev.Report})",
                    EndReason.RemoteHangUp => $"Call ended: the far end hung up ({ev.Report})",
                    _ => $"Call ended: {ev.Report}",
                };
                break;
        }
    }

    /// <summary>We declined the call that rings. The Core tells nothing more of a call it refused, so the status is settled here.</summary>
    public void Declined()
    {
        if (Call is not CallState.Incoming incoming) return;
        Call = new CallState.Idle();
        LastEnded = $"Declined the call from {incoming.From}";
    }
}

/// <summary>One line for the event log (Swift PhoneEvent.logLine).</summary>
public static class PhoneStatusLog
{
    private static string St(int? s) => s is { } v ? $" ({v.ToString(CultureInfo.InvariantCulture)})" : "";

    private static string Vid(bool v) => v ? " (video)" : "";

    public static string LogLine(PhoneEvent e) => e switch
    {
        PhoneEvent.Registered ev => $"registered, expires in {ev.Expires.ToString(CultureInfo.InvariantCulture)} s",
        PhoneEvent.RegistrationFailed ev => $"registration failed: {ev.Reason}" + St(ev.Status),
        PhoneEvent.RegistrationLost ev => $"registration lost: {ev.Reason}",
        PhoneEvent.Calling ev => $"calling {ev.Target}" + Vid(ev.Video),
        PhoneEvent.Ringing => "ringing at the far end",
        PhoneEvent.Incoming ev => $"incoming call from {ev.From}" + Vid(ev.Video),
        PhoneEvent.Answered ev => "call answered" + Vid(ev.Video),
        PhoneEvent.Held => "call on hold",
        PhoneEvent.Resumed => "call resumed",
        PhoneEvent.RemoteHold => "the far end holds the call",
        PhoneEvent.RemoteResume => "the far end resumed the call",
        PhoneEvent.HoldFailed ev => $"hold or resume refused ({ev.Status.ToString(CultureInfo.InvariantCulture)})",
        PhoneEvent.Cancelled ev => $"call from {ev.From} cancelled",
        PhoneEvent.Failed ev => $"call failed: {ev.Reason}" + St(ev.Status),
        PhoneEvent.Ended ev => $"call ended ({ev.Reason.TsName()}): {ev.Report}",
        PhoneEvent.Stopped => "stopped",
        PhoneEvent.Unknown ev => $"unknown event {ev.Code.ToString(CultureInfo.InvariantCulture)} status {ev.Status.ToString(CultureInfo.InvariantCulture)} {ev.Text}",
        _ => throw new ArgumentOutOfRangeException(nameof(e)),
    };
}
