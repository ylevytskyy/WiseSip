using Demo.Core.Kit;
using Demo.Core.Tests.Support;
using Xunit;

namespace Demo.Core.Tests.Kit;

// describe: PhoneStatus
public class PhoneStatusTests
{
    private static PhoneStatus Run(PhoneEvent[] events, PhoneStatus? from = null)
    {
        var s = (from ?? new PhoneStatus()).Copy();
        foreach (var e in events) s.Apply(e);
        return s;
    }

    [Fact(DisplayName = "registration")]
    public void Registration()
    {
        Assert.Equal(new RegistrationState.Registered(300), Run([new PhoneEvent.Registered(300)]).Registration);
        Assert.Equal(new RegistrationState.Failed("denied (403)"), Run([new PhoneEvent.RegistrationFailed(403, "denied"), new PhoneEvent.Stopped()]).Registration);
        Assert.Equal(new RegistrationState.Failed("timeout"), Run([new PhoneEvent.RegistrationFailed(null, "timeout")]).Registration);
        Assert.Equal(new RegistrationState.Failed("gone"), Run([new PhoneEvent.RegistrationLost("gone"), new PhoneEvent.Stopped()]).Registration);
        Assert.Equal(new RegistrationState.Idle(), Run([new PhoneEvent.Registered(60), new PhoneEvent.Stopped()]).Registration);
    }

    [Fact(DisplayName = "outgoing call that is answered and hung up")]
    public void OutgoingCallThatIsAnsweredAndHungUp()
    {
        var s = Run([new PhoneEvent.Calling("1002", true)]);
        Assert.Equal(new CallState.Dialing("1002"), s.Call);
        s.Apply(new PhoneEvent.Ringing());
        Assert.Equal(new CallState.RingingOut(), s.Call);
        s.Apply(new PhoneEvent.Answered(true));
        Assert.Equal(new CallState.Active(true, false, false), s.Call);
        s.Apply(new PhoneEvent.Held());
        Assert.Equal(new CallState.Active(true, true, false), s.Call);
        s.Apply(new PhoneEvent.Resumed());
        s.Apply(new PhoneEvent.RemoteHold());
        Assert.Equal(new CallState.Active(true, false, true), s.Call);
        s.Apply(new PhoneEvent.RemoteResume());
        Assert.Equal(new CallState.Active(true, false, false), s.Call);
        s.Apply(new PhoneEvent.Ended(EndReason.LocalHangUp, "10 s"));
        Assert.Equal(new CallState.Idle(), s.Call);
        Assert.Equal("Call ended: you hung up (10 s)", s.LastEnded);
    }

    [Fact(DisplayName = "end reasons")]
    public void EndReasons()
    {
        var b = Run([new PhoneEvent.Answered(false)]);
        Assert.Equal("Call ended: the far end hung up (r)", Run([new PhoneEvent.Ended(EndReason.RemoteHangUp, "r")], b).LastEnded);
        Assert.Equal("Call ended: r", Run([new PhoneEvent.Ended(EndReason.Other, "r")], b).LastEnded);
    }

    [Fact(DisplayName = "declining an incoming call returns to idle")]
    public void DecliningAnIncomingCallReturnsToIdle()
    {
        var s = Run([new PhoneEvent.Registered(300), new PhoneEvent.Incoming("sip:1001@h", true)]);
        s.Declined();
        Assert.Equal(new CallState.Idle(), s.Call);
        Assert.Equal("Declined the call from sip:1001@h", s.LastEnded);
        Assert.Equal(new RegistrationState.Registered(300), s.Registration);
        // With no call ringing it changes nothing.
        var active = Run([new PhoneEvent.Incoming("a", false), new PhoneEvent.Answered(false)]);
        var before = active.Copy();
        active.Declined();
        Assert.Equal(Dump.Of(before), Dump.Of(active));
    }

    [Fact(DisplayName = "incoming call")]
    public void IncomingCall()
    {
        var s = Run([new PhoneEvent.Incoming("sip:1001@h", true)]);
        Assert.Equal(new CallState.Incoming("sip:1001@h", true), s.Call);
        s.Apply(new PhoneEvent.Cancelled("sip:1001@h"));
        Assert.Equal(new CallState.Idle(), s.Call);
        Assert.Equal("Missed call from sip:1001@h", s.LastEnded);
    }

    [Fact(DisplayName = "failed call keeps reason")]
    public void FailedCallKeepsReason()
    {
        var s = Run([new PhoneEvent.Calling("9", false), new PhoneEvent.Failed(486, "busy")]);
        Assert.Equal(new CallState.Idle(), s.Call);
        Assert.Equal("Call failed: busy (486)", s.LastEnded);
        Assert.Equal("Call failed: no answer", Run([new PhoneEvent.Failed(null, "no answer")]).LastEnded);
    }

    [Fact(DisplayName = "new call clears last ended")]
    public void NewCallClearsLastEnded()
    {
        var s = Run([new PhoneEvent.Failed(null, "x"), new PhoneEvent.Calling("1", false)]);
        Assert.Null(s.LastEnded);
    }

    [Fact(DisplayName = "events out of state are ignored")]
    public void EventsOutOfStateAreIgnored()
    {
        Assert.Equal(new CallState.Idle(), Run([new PhoneEvent.Held(), new PhoneEvent.RemoteHold(), new PhoneEvent.Ringing(), new PhoneEvent.Resumed()]).Call);
        Assert.Equal(new CallState.Idle(), Run([new PhoneEvent.HoldFailed(488)]).Call);
    }

    [Fact(DisplayName = "log lines")]
    public void LogLines()
    {
        Assert.Equal("registered, expires in 300 s", PhoneStatusLog.LogLine(new PhoneEvent.Registered(300)));
        Assert.Equal("incoming call from sip:a@b (video)", PhoneStatusLog.LogLine(new PhoneEvent.Incoming("sip:a@b", true)));
        Assert.Equal("stopped", PhoneStatusLog.LogLine(new PhoneEvent.Stopped()));
    }
}
