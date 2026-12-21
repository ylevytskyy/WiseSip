using Demo.Core.Kit;
using Demo.Core.Tests.Support;
using Xunit;

namespace Demo.Core.Tests.Kit;

// describe: CallHistory
public class CallHistoryTests
{
    private static readonly DateTimeOffset T0 = DateTimeOffset.FromUnixTimeSeconds(1_000_000);

    private static DateTimeOffset At(double seconds) => T0.AddMilliseconds(seconds * 1000);

    [Fact(DisplayName = "an answered outgoing call is recorded with its duration")]
    public void AnAnsweredOutgoingCallIsRecordedWithItsDuration()
    {
        var h = new CallHistory();
        h.Apply(new PhoneEvent.Calling("1003", true), T0);
        Assert.Equal("1003", h.Current?.Peer);
        Assert.Null(h.Current?.AnsweredAt);
        h.Apply(new PhoneEvent.Ringing(), At(1));
        h.Apply(new PhoneEvent.Answered(true), At(2));
        Assert.Equal(At(2), h.Current?.AnsweredAt);
        h.Apply(new PhoneEvent.Ended(EndReason.RemoteHangUp, "r"), At(12));
        Assert.Null(h.Current);
        Assert.Single(h.Records);
        var r = h.Records[0];
        Assert.Equal("1003", r.Peer);
        Assert.Equal(Direction.Outgoing, r.Direction);
        Assert.True(r.Video);
        Assert.Equal(T0, r.StartedAt);
        Assert.Equal(new Outcome.Answered(10), r.Outcome);
    }

    [Fact(DisplayName = "the answer decides whether the call has video")]
    public void TheAnswerDecidesWhetherTheCallHasVideo()
    {
        var h = new CallHistory();
        h.Apply(new PhoneEvent.Incoming("sip:1001@h", true), T0);
        h.Apply(new PhoneEvent.Answered(false), At(1));
        h.Apply(new PhoneEvent.Ended(EndReason.LocalHangUp, ""), At(2));
        Assert.False(h.Records[0].Video);
        Assert.Equal(Direction.Incoming, h.Records[0].Direction);
    }

    [Fact(DisplayName = "a caller that gives up is a missed call")]
    public void ACallerThatGivesUpIsAMissedCall()
    {
        var h = new CallHistory();
        h.Apply(new PhoneEvent.Incoming("sip:1001@h", false), T0);
        h.Apply(new PhoneEvent.Cancelled("sip:1001@h"), At(3));
        Assert.Equal(new Outcome.Missed(), h.Records[0].Outcome);
        Assert.Equal(1, h.MissedCount);
    }

    [Fact(DisplayName = "declining is recorded")]
    public void DecliningIsRecorded()
    {
        var h = new CallHistory();
        h.Apply(new PhoneEvent.Incoming("sip:1001@h", true), T0);
        h.Declined();
        Assert.Null(h.Current);
        Assert.Equal(new Outcome.Declined(), h.Records[0].Outcome);
    }

    [Fact(DisplayName = "an outgoing call that fails keeps its reason")]
    public void AnOutgoingCallThatFailsKeepsItsReason()
    {
        var h = new CallHistory();
        h.Apply(new PhoneEvent.Calling("1009", false), T0);
        h.Apply(new PhoneEvent.Failed(404, "Not Found"), At(1));
        Assert.Equal(new Outcome.Failed("Not Found (404)"), h.Records[0].Outcome);
    }

    [Fact(DisplayName = "an outgoing call we gave up is cancelled, not failed")]
    public void AnOutgoingCallWeGaveUpIsCancelledNotFailed()
    {
        var h = new CallHistory();
        h.Apply(new PhoneEvent.Calling("1003", true), T0);
        h.HangUpRequested();
        h.Apply(new PhoneEvent.Failed(null, "cancelled"), At(1));
        Assert.Equal(new Outcome.Cancelled(), h.Records[0].Outcome);
    }

    [Fact(DisplayName = "a hang up of an answered call is not a cancel")]
    public void AHangUpOfAnAnsweredCallIsNotACancel()
    {
        var h = new CallHistory();
        h.Apply(new PhoneEvent.Calling("1003", true), T0);
        h.Apply(new PhoneEvent.Answered(true), At(1));
        h.HangUpRequested();
        h.Apply(new PhoneEvent.Ended(EndReason.LocalHangUp, ""), At(5));
        Assert.Equal(new Outcome.Answered(4), h.Records[0].Outcome);
    }

    [Fact(DisplayName = "stopping the phone closes the call")]
    public void StoppingThePhoneClosesTheCall()
    {
        var h = new CallHistory();
        h.Apply(new PhoneEvent.Calling("1003", true), T0);
        h.Apply(new PhoneEvent.Answered(true), At(1));
        h.Apply(new PhoneEvent.Stopped(), At(4));
        Assert.Null(h.Current);
        Assert.Equal(new Outcome.Answered(3), h.Records[0].Outcome);
    }

    [Fact(DisplayName = "the newest record is first and ids are unique")]
    public void TheNewestRecordIsFirstAndIdsAreUnique()
    {
        var h = new CallHistory();
        for (var i = 0; i < 3; i++)
        {
            h.Apply(new PhoneEvent.Calling($"10{i}", false), T0);
            h.Apply(new PhoneEvent.Failed(486, "Busy Here"), T0);
        }
        Assert.Equal(["102", "101", "100"], h.Records.Select(r => r.Peer));
        Assert.Equal(3, h.Records.Select(r => r.Id).Distinct().Count());
    }

    [Fact(DisplayName = "events have a log kind")]
    public void EventsHaveALogKind()
    {
        Assert.Equal(LogKind.Registration, CallHistoryLog.LogKind(new PhoneEvent.Registered(60)));
        Assert.Equal(LogKind.Error, CallHistoryLog.LogKind(new PhoneEvent.RegistrationFailed(403, "x")));
        Assert.Equal(LogKind.Call, CallHistoryLog.LogKind(new PhoneEvent.Answered(true)));
        Assert.Equal(LogKind.Hold, CallHistoryLog.LogKind(new PhoneEvent.Held()));
        Assert.Equal(LogKind.Error, CallHistoryLog.LogKind(new PhoneEvent.HoldFailed(491)));
        Assert.Equal(LogKind.Warning, CallHistoryLog.LogKind(new PhoneEvent.Cancelled("x")));
    }

    [Fact(DisplayName = "records of several accounts merge with unique ids, newest first")]
    public void RecordsOfSeveralAccountsMergeWithUniqueIdsNewestFirst()
    {
        var a = new CallHistory();
        var b = new CallHistory();
        a.Apply(new PhoneEvent.Calling("1173", false), T0);
        a.Apply(new PhoneEvent.Answered(false), At(1));
        a.Apply(new PhoneEvent.Ended(EndReason.RemoteHangUp, ""), At(5));
        b.Apply(new PhoneEvent.Incoming("sip:1174@h", false), At(2));
        b.Apply(new PhoneEvent.Cancelled("sip:1174@h"), At(3));
        Assert.Equal(a.Records[0].Id, b.Records[0].Id);

        var all = new CallHistory();
        all.Merge(b.Records);
        all.Merge(a.Records);
        Assert.Equal(["1173", "sip:1174@h"], all.Records.Select(r => r.Peer));
        Assert.Equal(2, all.Records.Select(r => r.Id).Distinct().Count());
        Assert.Equal(new Outcome.Answered(4), all.Records[0].Outcome);
        Assert.Equal(new Outcome.Missed(), all.Records[1].Outcome);
        Assert.Equal(1, all.MissedCount);

        // A later merge keeps the ids given before.
        var before = all.Records.Select(r => r.Id).ToList();
        all.Merge(a.Records);
        Assert.Equal(3, all.Records.Count);
        Assert.Equal(before, all.Records.Skip(1).Select(r => r.Id));
        Assert.Equal(3, all.Records.Select(r => r.Id).Distinct().Count());
    }

    // Not a Swift case: the 50-record cap and clear().
    [Fact(DisplayName = "keeps at most 50 records and clear empties them")]
    public void KeepsAtMost50RecordsAndClearEmptiesThem()
    {
        var h = new CallHistory();
        for (var i = 0; i < 55; i++)
        {
            h.Apply(new PhoneEvent.Calling(i.ToString(System.Globalization.CultureInfo.InvariantCulture), false), T0);
            h.Apply(new PhoneEvent.Failed(486, "Busy"), T0);
        }
        Assert.Equal(50, h.Records.Count);
        Assert.Equal("54", h.Records[0].Peer);
        h.Clear();
        Assert.Empty(h.Records);
    }
}
