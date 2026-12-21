using Demo.Core.Kit;
using Demo.Core.Model;
using Demo.Core.Phone;
using Demo.Core.Tests.Support;
using Demo.Core.View;
using Xunit;
using CallState = Demo.Core.Kit.CallState;
using PhoneCallState = Demo.Core.Phone.CallState;
using PhoneEvent = Demo.Core.Phone.PhoneEvent;

namespace Demo.Core.Tests.Model;

// Port of platforms/expo/wise_sip_demo/src/model/__tests__/phoneModel.test.ts, the part of slice P2: lines 42-515 (calls, statistics, hold,
// tones, ending, incoming, two accounts, far end, camera and microphone) and 568-657 (the dialer except :560 and :622, which P1 did;
// the launch flags). 'switching accounts off' (:516-557) and 'shutting the model down' (:658-673) are P3.
public class PhoneModelCallsTests
{
    private const string K1 = "1001@127.0.0.1";
    private const string K3 = "1003@127.0.0.1";
    private const string From1003 = "sip:1003@172.20.0.2";

    private static string[][] Lines(IEnumerable<LogEntryView> log) => log.Select(e => new[] { e.Time, e.Kind.TsName(), e.Text }).ToArray();

    private static string[] Acts(CallRowView r) => r.Actions.Select(a => a.TsName()).ToArray();

    /// <summary>Both accounts registered; the clock is 300 ms on.</summary>
    private static async Task<RigInstance> Registered()
    {
        var rig = await Rig.MakeRig();
        await rig.Advance(300);
        return rig;
    }

    /// <summary>1001 dials 1003 with video, as the Video button does.</summary>
    private static async Task DialVideo(RigInstance rig, string target = "1003")
    {
        rig.Model.Actions.SetTarget(target);
        rig.Model.Actions.Call(true);
        await rig.Advance(0);
    }

    /// <summary>1001 has dialed 1003 with video and been answered; the clock is at the answer.</summary>
    private static async Task<RigInstance> InCall()
    {
        var rig = await Registered();
        await DialVideo(rig);
        await rig.Advance(2000);
        return rig;
    }

    /// <summary>Stands in for jest.spyOn: counts the calls of the phone that the model makes.</summary>
    private sealed class CountingPhone(IWiseSipPhone inner) : IWiseSipPhone
    {
        public int StatsCalls { get; private set; }
        public List<AccountsOptions> CreateAccountsCalls { get; } = [];

        public Task CreateAccounts(AccountsOptions options)
        {
            CreateAccountsCalls.Add(options);
            return inner.CreateAccounts(options);
        }

        public Task<CallStats?> Stats(string call)
        {
            StatsCalls += 1;
            return inner.Stats(call);
        }

        public Task<PhoneError?> Stop() => inner.Stop();
        public Task<IReadOnlyList<Account>> List() => inner.List();
        public Task<IReadOnlyList<CallInfo>> Calls() => inner.Calls();
        public Task<string> Add(Account account) => inner.Add(account);
        public Task Remove(string phone) => inner.Remove(phone);
        public Task<string> StartCall(string phone, string target, bool video) => inner.StartCall(phone, target, video);
        public Task Answer(string call, bool video) => inner.Answer(call, video);
        public Task Decline(string call) => inner.Decline(call);
        public Task HangUp(string call) => inner.HangUp(call);
        public Task Hold(string call) => inner.Hold(call);
        public Task Resume(string call) => inner.Resume(call);
        public Task SendDtmf(string call, string digits) => inner.SendDtmf(call, digits);
        public Task Merge(IReadOnlyList<string> calls) => inner.Merge(calls);
        public Task Split(string call) => inner.Split(call);
        public Task Focus(string call) => inner.Focus(call);
        public Task SetMuted(string phone, bool muted) => inner.SetMuted(phone, muted);
        public Task SetCameraEnabled(string phone, bool enabled) => inner.SetCameraEnabled(phone, enabled);
        public Action Subscribe(Action<PhoneEvent> listener) => inner.Subscribe(listener);
    }

    // describe: a call made from the dialer
    [Fact(DisplayName = "shows dialing with a Cancel-only call row and the calling line once Video is pressed")]
    public async Task ShowsDialing()
    {
        var rig = await Registered();
        await DialVideo(rig);
        var v = rig.View();
        Assert.Equal(new CallState.Dialing("1003"), v.Call.Status);
        Assert.Equal("1003", v.Call.Peer);
        Assert.Equal(
            Dump.Of(new[] { new CallRowView(K1, K1, "1003", Direction.Outgoing, CallPhase.Dialing, CallMode.Idle, false, true, K1 + "/1", null, [CallAction.HangUp]) }),
            Dump.Of(v.Call.Rows));
        Assert.Equal(K1, v.Call.FocusId);
        Assert.False(v.Call.CanMerge);
        Assert.False(v.Dialer.CanCall);
        Assert.Equal(Dump.Of(new[] { new[] { "07:05:13", "call", "1001: calling 1003 (video)" } }), Dump.Of(Lines(v.Log).TakeLast(1)));
    }

    [Fact(DisplayName = "shows ringing out once the far end rings")]
    public async Task ShowsRingingOut()
    {
        var rig = await Registered();
        await DialVideo(rig);
        await rig.Advance(500);
        var v = rig.View();
        Assert.Equal(new CallState.RingingOut(), v.Call.Status);
        Assert.Equal(
            Dump.Of(new object[][] { [CallPhase.RingingOut, CallMode.Idle, new[] { "hangUp" }] }),
            Dump.Of(v.Call.Rows.Select(r => new object[] { r.Phase, r.Mode, Acts(r) })));
        Assert.Equal(Dump.Of(new[] { new[] { "07:05:13", "call", "1001: ringing at the far end" } }), Dump.Of(Lines(v.Log).TakeLast(1)));
    }

    [Fact(DisplayName = "shows an active private call with Hold and End once the far end answers, and its clock at 0")]
    public async Task ShowsActivePrivateCall()
    {
        var rig = await Registered();
        await DialVideo(rig);
        await rig.Advance(2000);
        var v = rig.View();
        Assert.Equal(new CallState.Active(true, false, false), v.Call.Status);
        Assert.Equal(0, v.Call.ElapsedSeconds);
        Assert.Equal(
            Dump.Of(new[] { new CallRowView(K1, K1, "1003", Direction.Outgoing, CallPhase.Active, CallMode.Private, false, true, K1 + "/1", 0, [CallAction.Hold, CallAction.HangUp]) }),
            Dump.Of(v.Call.Rows));
        Assert.True(v.Call.SyntheticCall);
        Assert.Null(v.Stats);
        Assert.Equal(Dump.Of(new[] { new[] { "07:05:15", "call", "1001: call answered (video)" } }), Dump.Of(Lines(v.Log).TakeLast(1)));
    }

    [Fact(DisplayName = "counts the call clock in whole seconds from the answer")]
    public async Task CountsWholeSeconds()
    {
        var rig = await Registered();
        await DialVideo(rig);
        await rig.Advance(2000 + 3999);
        Assert.Equal(3, rig.View().Call.ElapsedSeconds);
        Assert.Equal(3, rig.View().Call.Rows[0].ElapsedSeconds);
    }

    // describe: the statistics of a running call
    [Fact(DisplayName = "polls the phone every second: counters at once, rates from the second sample, and the far end's picture once frames decode")]
    public async Task PollsThePhoneEverySecond()
    {
        var rig = await InCall();
        Assert.Null(rig.View().Stats);
        Assert.False(rig.View().Call.HasRemotePicture);
        await rig.Advance(1000);
        var first = rig.View();
        // 1 s at 50 audio and 15 video packets a second, 800 bytes a video packet.
        Assert.Equal(
            Dump.Of(new StatsView([], 0, new CallCounters(50, 50, 0, 15, 15, 15, 15, 1, 0, 0, 12000))),
            Dump.Of(first.Stats));
        Assert.True(first.Call.HasRemotePicture);
        await rig.Advance(1000);
        var second = rig.View();
        Assert.Equal(
            Dump.Of(new[] { new RatePoint(Second: 2, VideoKbitOut: 96, FpsIn: 15, FpsOut: 15, AudioPacketsIn: 50, LossPercent: 0) }),
            Dump.Of(second.Stats?.Rates));
        Assert.Equal(100, second.Stats?.Counters?.AudioRtpReceived);
    }

    // describe: holding and resuming
    [Fact(DisplayName = "holds the call: status held, the row held with Resume and End, one hold line in the log")]
    public async Task HoldsTheCall()
    {
        var rig = await InCall();
        rig.Model.Actions.ToggleHold();
        await rig.Advance(0);
        var v = rig.View();
        Assert.Equal(new CallState.Active(true, true, false), v.Call.Status);
        Assert.Equal(
            Dump.Of(new object[][] { [CallMode.Held, new[] { "resume", "hangUp" }] }),
            Dump.Of(v.Call.Rows.Select(r => new object[] { r.Mode, Acts(r) })));
        Assert.Equal(Dump.Of(new[] { new[] { "07:05:15", "hold", "1001: call on hold" } }), Dump.Of(Lines(v.Log).TakeLast(1)));
    }

    [Fact(DisplayName = "resumes the held call: private again with Hold and End, a resumed line in the log")]
    public async Task ResumesTheHeldCall()
    {
        var rig = await InCall();
        rig.Model.Actions.ToggleHold();
        await rig.Advance(0);
        rig.Model.Actions.ToggleHold();
        await rig.Advance(0);
        var v = rig.View();
        Assert.Equal(new CallState.Active(true, false, false), v.Call.Status);
        Assert.Equal(
            Dump.Of(new object[][] { [CallMode.Private, new[] { "hold", "hangUp" }] }),
            Dump.Of(v.Call.Rows.Select(r => new object[] { r.Mode, Acts(r) })));
        Assert.Equal(Dump.Of(new[] { new[] { "07:05:15", "hold", "1001: call resumed" } }), Dump.Of(Lines(v.Log).TakeLast(1)));
    }

    // describe: tones, mute and camera
    [Fact(DisplayName = "sends each keypad key of a running call as a tone, shows them in the dialer and logs each")]
    public async Task SendsKeypadTones()
    {
        var rig = await InCall();
        rig.Model.Actions.TypeKey("5");
        rig.Model.Actions.TypeKey("#");
        await rig.Advance(0);
        var v = rig.View();
        Assert.Equal("5#", v.Dialer.SentDigits);
        Assert.Equal("1003", v.Dialer.Target);
        Assert.Equal("5#", rig.Sim.SentDigits(K1 + "/1"));
        Assert.Equal(
            Dump.Of(new[] { new[] { "07:05:15", "call", "sent the tone 5" }, new[] { "07:05:15", "call", "sent the tone #" } }),
            Dump.Of(Lines(v.Log).TakeLast(2)));
    }

    [Fact(DisplayName = "types a key of an idle dialer onto the number line")]
    public async Task TypesAKeyOntoTheNumberLine()
    {
        var rig = await Registered();
        rig.Model.Actions.TypeKey("1");
        rig.Model.Actions.TypeKey("0");
        await rig.Advance(0);
        Assert.Equal("10", rig.View().Dialer.Target);
        Assert.True(rig.View().Dialer.CanCall);
    }

    [Fact(DisplayName = "mutes every phone and shows the muted call")]
    public async Task MutesEveryPhone()
    {
        var rig = await InCall();
        rig.Model.Actions.ToggleMute();
        await rig.Advance(0);
        Assert.True(rig.View().Call.Muted);
        Assert.Equal([true, true], [rig.Sim.IsMuted(K1), rig.Sim.IsMuted(K3)]);
        rig.Model.Actions.ToggleMute();
        await rig.Advance(0);
        Assert.False(rig.View().Call.Muted);
        Assert.False(rig.Sim.IsMuted(K1));
    }

    [Fact(DisplayName = "turns the camera of every phone off and shows it")]
    public async Task TurnsTheCameraOff()
    {
        var rig = await InCall();
        rig.Model.Actions.ToggleCamera();
        await rig.Advance(0);
        Assert.False(rig.View().Call.CameraEnabled);
        Assert.Equal([false, false], [rig.Sim.IsCameraEnabled(K1), rig.Sim.IsCameraEnabled(K3)]);
    }

    // NOT-1:1 (phoneModel.test.ts:213): Create completes synchronously in C#, so the phones exist before ToggleMute runs and the
    // test does not prove the case (a phone made after the switch was set); see the P2 report.
    [Fact(DisplayName = "gives a phone made after the switch was set the switch as it is")]
    public async Task GivesAPhoneMadeAfterTheSwitchTheSwitchAsItIs()
    {
        var rig = await Rig.MakeRig(new RigOptions { NoSettle = true });
        rig.Model.Actions.ToggleMute();
        await rig.Advance(300);
        Assert.True(rig.Sim.IsMuted(K1));
    }

    // describe: ending a call
    [Fact(DisplayName = "hangs up the running call: idle again, the report in the log, the call in the recents with its length")]
    public async Task HangsUpTheRunningCall()
    {
        var rig = await InCall();
        await rig.Advance(3000);
        rig.Model.Actions.HangUp();
        await rig.Advance(0);
        var v = rig.View();
        const string report = "ENDED reason=local-bye duration=3.0 rtp_sent=150 rtp_received=150 rtp_lost=0";
        Assert.Equal(new CallState.Idle(), v.Call.Status);
        Assert.Empty(v.Call.Rows);
        Assert.Null(v.Call.FocusId);
        Assert.Null(v.Call.Peer);
        Assert.Equal(report, v.Call.LastReport);
        Assert.Null(v.Stats);
        Assert.Equal(Dump.Of(new[] { new[] { "07:05:18", "call", "1001: call ended (localHangUp): " + report } }), Dump.Of(Lines(v.Log).TakeLast(1)));
        Assert.Equal(
            Dump.Of(new ViewState.RecentsView([new RecentView(0, "1003", Direction.Outgoing, true, "07:05:13", new CallOutcome.Answered(3))], 0)),
            Dump.Of(v.Recents));
        Assert.True(v.Dialer.CanCall);
    }

    [Fact(DisplayName = "stops polling the phone for statistics once the call is over")]
    public async Task StopsPollingOnceTheCallIsOver()
    {
        CountingPhone? spy = null;
        var rig = await Rig.MakeRig(new RigOptions { Model = o => o with { Phone = spy = new CountingPhone(o.Phone) } });
        await rig.Advance(300);
        await DialVideo(rig);
        await rig.Advance(2000);
        await rig.Advance(2000);
        rig.Model.Actions.HangUp();
        await rig.Advance(0);
        var before = spy!.StatsCalls;
        await rig.Advance(5000);
        Assert.Equal(before, spy.StatsCalls);
        // The spy must be able to see calls at all: the two polls of the running call counted.
        Assert.True(before > 0);
    }

    [Fact(DisplayName = "cancels a call that still rings out: a cancelled record and no report")]
    public async Task CancelsACallThatStillRingsOut()
    {
        var rig = await Registered();
        await DialVideo(rig);
        await rig.Advance(500);
        rig.Model.Actions.HangUp();
        await rig.Advance(0);
        var v = rig.View();
        Assert.Equal(new CallState.Idle(), v.Call.Status);
        Assert.Equal(Dump.Of(new[] { new[] { "07:05:13", "error", "1001: call failed: cancelled" } }), Dump.Of(Lines(v.Log).TakeLast(1)));
        Assert.Equal(
            Dump.Of(new object[][] { ["1003", new CallOutcome.Cancelled()] }),
            Dump.Of(v.Recents.Records.Select(r => new object[] { r.Peer, r.Outcome })));
        Assert.Null(v.Call.LastReport);
    }

    // describe: a call that comes in
    private static async Task Ringing(RigInstance rig, string key = K1)
    {
        rig.Sim.InjectIncoming(key, From1003, true);
        await rig.Advance(0);
    }

    [Fact(DisplayName = "rings: an incoming status, a row with Answer and Decline, the incoming line")]
    public async Task Rings()
    {
        var rig = await Registered();
        await Ringing(rig);
        var v = rig.View();
        Assert.Equal(new CallState.Incoming(From1003, true), v.Call.Status);
        Assert.Equal(From1003, v.Call.Peer);
        Assert.Equal(
            Dump.Of(new[] { new CallRowView(K1, K1, From1003, Direction.Incoming, CallPhase.Incoming, CallMode.Idle, false, true, K1 + "/1", null, [CallAction.Answer, CallAction.Decline]) }),
            Dump.Of(v.Call.Rows));
        Assert.Equal(
            Dump.Of(new[] { new[] { "07:05:13", "call", "1001: incoming call from sip:1003@172.20.0.2 (video)" } }),
            Dump.Of(Lines(v.Log).TakeLast(1)));
        Assert.False(v.Dialer.CanCall);
    }

    [Fact(DisplayName = "declines the ringing call: idle again, a declined record, the declined line, nothing else from the phone")]
    public async Task DeclinesTheRingingCall()
    {
        var rig = await Registered();
        await Ringing(rig);
        rig.Model.Actions.Decline(K1);
        await rig.Advance(0);
        var v = rig.View();
        Assert.Equal(new CallState.Idle(), v.Call.Status);
        Assert.Empty(v.Call.Rows);
        Assert.Equal(
            Dump.Of(new[]
            {
                new[] { "07:05:13", "call", "1001: incoming call from sip:1003@172.20.0.2 (video)" },
                new[] { "07:05:13", "call", "call declined on 1001@127.0.0.1" },
            }),
            Dump.Of(Lines(v.Log).TakeLast(2)));
        Assert.Equal(
            Dump.Of(new ViewState.RecentsView([new RecentView(0, From1003, Direction.Incoming, true, "07:05:13", new CallOutcome.Declined())], 0)),
            Dump.Of(v.Recents));
    }

    [Fact(DisplayName = "answers with audio only: an active audio call, its row private with Hold and End")]
    public async Task AnswersWithAudioOnly()
    {
        var rig = await Registered();
        await Ringing(rig);
        rig.Model.Actions.Answer(K1, false);
        await rig.Advance(0);
        var v = rig.View();
        Assert.Equal(new CallState.Active(false, false, false), v.Call.Status);
        Assert.Equal(
            Dump.Of(new[] { new CallRowView(K1, K1, From1003, Direction.Incoming, CallPhase.Active, CallMode.Private, false, false, K1 + "/1", 0, [CallAction.Hold, CallAction.HangUp]) }),
            Dump.Of(v.Call.Rows));
        Assert.Equal(Dump.Of(new[] { new[] { "07:05:13", "call", "1001: call answered" } }), Dump.Of(Lines(v.Log).TakeLast(1)));
    }

    [Fact(DisplayName = "records a call the caller gave up on as missed, tells it with a toast that leaves after 4 seconds")]
    public async Task RecordsAMissedCall()
    {
        var rig = await Registered();
        await Ringing(rig);
        var call = (await rig.Sim.Calls())[0];
        rig.Sim.FarHangUp(call.Id);
        await rig.Advance(0);
        var v = rig.View();
        Assert.Equal(new CallState.Idle(), v.Call.Status);
        Assert.Equal(
            Dump.Of(new[] { new[] { "07:05:13", "warning", "1001: call from sip:1003@172.20.0.2 cancelled" } }),
            Dump.Of(Lines(v.Log).TakeLast(1)));
        Assert.Equal(
            Dump.Of(new ViewState.RecentsView([new RecentView(0, From1003, Direction.Incoming, true, "07:05:13", new CallOutcome.Missed())], 1)),
            Dump.Of(v.Recents));
        Assert.Equal(Dump.Of(new ToastView("toastMissedCall", [], "phone.arrow.down.left")), Dump.Of(v.Toast));
        await rig.Advance(3999);
        Assert.NotNull(rig.View().Toast);
        await rig.Advance(1);
        Assert.Null(rig.View().Toast);
    }

    /// <summary>1001 is in a call with 1003 (video), then 1003 calls 1005 (video) from the "Call from" choice and is answered.</summary>
    private static async Task<RigInstance> TwoCalls()
    {
        var rig = await InCall();
        rig.Model.Actions.SetDialFrom(K3);
        rig.Model.Actions.SetTarget("1005");
        rig.Model.Actions.Call(true);
        await rig.Advance(0);
        await rig.Advance(2000);
        return rig;
    }

    // describe: two accounts
    [Fact(DisplayName = "calls from the account chosen in \"Call from\"")]
    public async Task CallsFromTheChosenAccount()
    {
        var rig = await Registered();
        Assert.Equal(K1, rig.View().Dialer.FromAccountId);
        rig.Model.Actions.SetDialFrom(K3);
        rig.Model.Actions.SetTarget("1005");
        rig.Model.Actions.Call(true);
        await rig.Advance(0);
        var v = rig.View();
        Assert.Equal(K3, v.Dialer.FromAccountId);
        Assert.Equal(
            Dump.Of(new object[][] { [K3, K3, "1005", CallPhase.Dialing] }),
            Dump.Of(v.Call.Rows.Select(r => new object[] { r.Id, r.AccountLabel, r.Peer, r.Phase })));
        Assert.Equal(Dump.Of(new[] { new[] { "07:05:13", "call", "1003: calling 1005 (video)" } }), Dump.Of(Lines(v.Log).TakeLast(1)));
    }

    [Fact(DisplayName = "answering a second call gives it the focus and holds the first; both video calls get a tile once they show pictures")]
    public async Task AnsweringASecondCallHoldsTheFirst()
    {
        var rig = await TwoCalls();
        var v = rig.View();
        Assert.Equal(
            Dump.Of(new object[][] { [K1, CallMode.Held, new[] { "resume", "hangUp" }], [K3, CallMode.Private, new[] { "hold", "hangUp" }] }),
            Dump.Of(v.Call.Rows.Select(r => new object[] { r.Id, r.Mode, Acts(r) })));
        Assert.Equal(K3, v.Call.FocusId);
        Assert.Equal("1005", v.Call.Peer);
        Assert.True(v.Call.CanMerge);
        // NOT-1:1 (phoneModel.test.ts:374, phoneModel.ts:723-735): TS expects { K1: false, K3: false } here. In TS the stats poll of
        // the first call, due 1 s after its answer, fires inside the clock advance but its continuation (after `await phone.stats`)
        // runs only after the advance, when the focus has moved to the second call, so `mediaCall !== call` drops the sample. In C#
        // the awaited task is already complete, the continuation runs inline, and the first call's picture is recorded at once.
        Assert.Equal(Dump.Of(new[] { new CallTile(K1, true), new CallTile(K3, false) }), Dump.Of(v.Call.Tiles));
        await rig.Advance(1000);
        Assert.Equal(Dump.Of(new[] { new CallTile(K1, true), new CallTile(K3, true) }), Dump.Of(rig.View().Call.Tiles));
    }

    [Fact(DisplayName = "merges the two calls: both merged with Split and End, nothing left to merge, the first call resumed in the log")]
    public async Task MergesTheTwoCalls()
    {
        var rig = await TwoCalls();
        rig.Model.Actions.Merge();
        await rig.Advance(0);
        var v = rig.View();
        Assert.Equal(
            Dump.Of(new object[][] { [K1, CallMode.Merged, new[] { "split", "hangUp" }], [K3, CallMode.Merged, new[] { "split", "hangUp" }] }),
            Dump.Of(v.Call.Rows.Select(r => new object[] { r.Id, r.Mode, Acts(r) })));
        Assert.False(v.Call.CanMerge);
        Assert.Equal(K1, v.Call.FocusId);
        Assert.Equal(Dump.Of(new[] { new[] { "07:05:17", "hold", "1001: call resumed" } }), Dump.Of(Lines(v.Log).TakeLast(1)));
    }

    [Fact(DisplayName = "splits a call out of the conference: it is private and the other one is held")]
    public async Task SplitsACallOutOfTheConference()
    {
        var rig = await TwoCalls();
        rig.Model.Actions.Merge();
        await rig.Advance(0);
        rig.Model.Actions.Split(K1);
        await rig.Advance(0);
        var v = rig.View();
        Assert.Equal(
            Dump.Of(new object[][] { [K1, CallMode.Private, new[] { "hold", "hangUp" }], [K3, CallMode.Held, new[] { "resume", "hangUp" }] }),
            Dump.Of(v.Call.Rows.Select(r => new object[] { r.Id, r.Mode, Acts(r) })));
        Assert.Equal(K1, v.Call.FocusId);
        Assert.True(v.Call.CanMerge);
        Assert.Equal(Dump.Of(new[] { new[] { "07:05:17", "hold", "1003: call on hold" } }), Dump.Of(Lines(v.Log).TakeLast(1)));
    }

    [Fact(DisplayName = "tells that a call in a conference cannot be held: an error line and a toast with the reason")]
    public async Task TellsThatAConferenceCallCannotBeHeld()
    {
        var rig = await TwoCalls();
        rig.Model.Actions.Merge();
        await rig.Advance(0);
        rig.Model.Actions.ToggleHold();
        await rig.Advance(0);
        var v = rig.View();
        Assert.Equal(Dump.Of(new[] { new[] { "07:05:17", "error", "hold refused on 1001@127.0.0.1: merged" } }), Dump.Of(Lines(v.Log).TakeLast(1)));
        Assert.Equal(Dump.Of(new ToastView("toastHoldRefused", ["merged"], "exclamationmark.triangle.fill")), Dump.Of(v.Toast));
    }

    [Fact(DisplayName = "shows a call that comes in on the other account while one runs, and keeps the running call in focus")]
    public async Task ShowsACallOnTheOtherAccount()
    {
        var rig = await InCall();
        rig.Sim.InjectIncoming(K3, From1003, false);
        await rig.Advance(0);
        var v = rig.View();
        Assert.Equal(
            Dump.Of(new object[][]
            {
                [K1, CallPhase.Active, CallMode.Private, new[] { "hold", "hangUp" }],
                [K3, CallPhase.Incoming, CallMode.Idle, new[] { "answer", "decline" }],
            }),
            Dump.Of(v.Call.Rows.Select(r => new object[] { r.Id, r.Phase, r.Mode, Acts(r) })));
        Assert.Equal(K1, v.Call.FocusId);
        Assert.Equal(new CallState.Active(true, false, false), v.Call.Status);
        Assert.False(v.Call.CanMerge);
        Assert.Equal(Dump.Of(new[] { new[] { "07:05:15", "call", "1003: incoming call from sip:1003@172.20.0.2" } }), Dump.Of(Lines(v.Log).TakeLast(1)));
    }

    [Fact(DisplayName = "declines the second call without touching the running one")]
    public async Task DeclinesTheSecondCall()
    {
        var rig = await InCall();
        rig.Sim.InjectIncoming(K3, From1003, false);
        await rig.Advance(0);
        rig.Model.Actions.Decline(K3);
        await rig.Advance(0);
        var v = rig.View();
        Assert.Equal(
            Dump.Of(new object[][] { [K1, CallPhase.Active, CallMode.Private] }),
            Dump.Of(v.Call.Rows.Select(r => new object[] { r.Id, r.Phase, r.Mode })));
        Assert.Equal(
            Dump.Of(new object[][] { [From1003, new CallOutcome.Declined()] }),
            Dump.Of(v.Recents.Records.Select(r => new object[] { r.Peer, r.Outcome })));
    }

    // describe: what the far end does
    [Fact(DisplayName = "shows that the far end holds the call, and that it resumed")]
    public async Task ShowsThatTheFarEndHoldsTheCall()
    {
        var rig = await InCall();
        rig.Sim.SetRemoteHold(K1 + "/1", true);
        await rig.Advance(0);
        var v = rig.View();
        Assert.Equal(new CallState.Active(true, false, true), v.Call.Status);
        Assert.True(v.Call.Rows[0].RemoteHeld);
        Assert.Equal(Dump.Of(new[] { new[] { "07:05:15", "hold", "1001: the far end holds the call" } }), Dump.Of(Lines(v.Log).TakeLast(1)));
        rig.Sim.SetRemoteHold(K1 + "/1", false);
        await rig.Advance(0);
        v = rig.View();
        Assert.Equal(new CallState.Active(true, false, false), v.Call.Status);
        Assert.Equal(Dump.Of(new[] { new[] { "07:05:15", "hold", "1001: the far end resumed the call" } }), Dump.Of(Lines(v.Log).TakeLast(1)));
    }

    [Fact(DisplayName = "records a call the far end hung up as answered, with the far end as the reason")]
    public async Task RecordsACallTheFarEndHungUp()
    {
        var rig = await InCall();
        await rig.Advance(2000);
        rig.Sim.FarHangUp(K1 + "/1");
        await rig.Advance(0);
        var v = rig.View();
        const string report = "ENDED reason=remote-bye duration=2.0 rtp_sent=100 rtp_received=100 rtp_lost=0";
        Assert.Equal(Dump.Of(new[] { new[] { "07:05:17", "call", "1001: call ended (remoteHangUp): " + report } }), Dump.Of(Lines(v.Log).TakeLast(1)));
        Assert.Equal(Dump.Of(new CallOutcome[] { new CallOutcome.Answered(2) }), Dump.Of(v.Recents.Records.Select(r => r.Outcome)));
        Assert.Equal(report, v.Call.LastReport);
    }

    [Fact(DisplayName = "shows a refused call as failed, with the status, in the log and the recents")]
    public async Task ShowsARefusedCallAsFailed()
    {
        var rig = await Rig.MakeRig(new RigOptions { Sim = new SimulatedOptions { FarEnd = _ => new FarEnd.Refuse(CallEndKind.Busy) } });
        await rig.Advance(300);
        await DialVideo(rig);
        await rig.Advance(500);
        var v = rig.View();
        Assert.Equal(new CallState.Idle(), v.Call.Status);
        Assert.Equal(Dump.Of(new[] { new[] { "07:05:13", "error", "1001: call failed: Busy Here (486)" } }), Dump.Of(Lines(v.Log).TakeLast(1)));
        Assert.Equal(
            Dump.Of(new object[][] { ["1003", new CallOutcome.Failed("Busy Here (486)")] }),
            Dump.Of(v.Recents.Records.Select(r => new object[] { r.Peer, r.Outcome })));
    }

    [Fact(DisplayName = "shows a refused registration as failed, with the reason and status")]
    public async Task ShowsARefusedRegistrationAsFailed()
    {
        var rig = await Rig.MakeRig(new RigOptions { Sim = new SimulatedOptions { Registrar = _ => (403, "Forbidden") } });
        await rig.Advance(300);
        var v = rig.View();
        Assert.False(v.IsRegistered);
        Assert.Equal(new RegistrationState.Failed("Forbidden (403)"), v.Registration);
        Assert.Equal(
            Dump.Of(new RegistrationState[] { new RegistrationState.Failed("Forbidden (403)"), new RegistrationState.Failed("Forbidden (403)") }),
            Dump.Of(v.Accounts.Select(a => a.Registration)));
        Assert.Equal(
            Dump.Of(new[]
            {
                new[] { "07:05:13", "error", "1001: registration failed: Forbidden (403)" },
                new[] { "07:05:13", "error", "1003: registration failed: Forbidden (403)" },
            }),
            Dump.Of(Lines(v.Log).Skip(3)));
    }

    // describe: the camera and microphone
    [Fact(DisplayName = "tells a refused microphone and camera in the log and a toast, and calls on without them")]
    public async Task TellsARefusedMicrophoneAndCamera()
    {
        var rig = await Rig.MakeRig(new RigOptions { Synthetic = false, Model = o => o with { RequestAccess = _ => Task.FromResult(false) } });
        await rig.Advance(300);
        await DialVideo(rig);
        var v = rig.View();
        Assert.Equal(
            Dump.Of(new[]
            {
                new[] { "07:05:13", "warning", "microphone access denied: sending silence for this call" },
                new[] { "07:05:13", "warning", "camera access denied: sending no picture for this call" },
                new[] { "07:05:13", "call", "1001: calling 1003 (video)" },
            }),
            Dump.Of(Lines(v.Log).TakeLast(3)));
        Assert.Equal(Dump.Of(new ToastView("toastNoCameraAccess", [], "video.slash.fill")), Dump.Of(v.Toast));
        Assert.False(v.Call.SyntheticCall);
    }

    // describe: the dialer
    [Fact(DisplayName = "does not call a blank number")]
    public async Task DoesNotCallABlankNumber()
    {
        var rig = await Registered();
        rig.Model.Actions.SetTarget("  ");
        rig.Model.Actions.Call(true);
        await rig.Advance(0);
        Assert.Equal(new CallState.Idle(), rig.View().Call.Status);
        Assert.False(rig.View().Dialer.CanCall);
    }

    [Fact(DisplayName = "calls the far end of an earlier outgoing call again, with the same media")]
    public async Task CallsTheFarEndOfAnEarlierOutgoingCallAgain()
    {
        var rig = await InCall();
        rig.Model.Actions.HangUp();
        await rig.Advance(0);
        rig.Model.Actions.SetTarget("");
        rig.Model.Actions.Redial(0);
        await rig.Advance(0);
        var v = rig.View();
        Assert.Equal("1003", v.Dialer.Target);
        Assert.Equal(new CallState.Dialing("1003"), v.Call.Status);
        Assert.True(v.Call.Rows[0].Video);
    }

    [Fact(DisplayName = "calls back the user of an earlier incoming call")]
    public async Task CallsBackTheUserOfAnEarlierIncomingCall()
    {
        var rig = await Registered();
        rig.Sim.InjectIncoming(K1, From1003, false);
        await rig.Advance(0);
        rig.Model.Actions.Decline(K1);
        await rig.Advance(0);
        rig.Model.Actions.Redial(0);
        await rig.Advance(0);
        var v = rig.View();
        Assert.Equal("1003", v.Dialer.Target);
        Assert.Equal(new CallState.Dialing("1003"), v.Call.Status);
        Assert.False(v.Call.Rows[0].Video);
    }

    [Fact(DisplayName = "makes the phone with the test pattern and tone when launched with --synthetic, with the camera and microphone otherwise")]
    public async Task MakesThePhoneWithTheRightMedia()
    {
        var spies = new List<CountingPhone>();
        RigOptions Make(bool synthetic) => new()
        {
            Synthetic = synthetic,
            Model = o =>
            {
                var spy = new CountingPhone(o.Phone);
                spies.Add(spy);
                return o with { Phone = spy };
            },
        };
        await Rig.MakeRig(Make(true));
        await Rig.MakeRig(Make(false));
        Assert.Equal(
            Dump.Of(new[] { new AccountsOptions(MediaMode.Synthetic), new AccountsOptions(MediaMode.Automatic) }),
            Dump.Of(spies.SelectMany(s => s.CreateAccountsCalls)));
    }

    [Fact(DisplayName = "refuses the source switch once the accounts are made: the media source is theirs")]
    public async Task RefusesTheSourceSwitchOnceTheAccountsAreMade()
    {
        var rig = await Registered();
        var dialer = rig.View().Dialer;
        Assert.True(dialer.SyntheticSource);
        Assert.False(dialer.CanChangeSource);
        rig.Model.Actions.SetSyntheticSource(false);
        Assert.True(rig.View().Dialer.SyntheticSource);
    }

    // describe: the launch flags
    [Fact(DisplayName = "answers a call that comes in by itself with --auto-answer, with video")]
    public async Task AnswersByItselfWithAutoAnswer()
    {
        var rig = await Rig.MakeRig(new RigOptions { ExtraArgs = ["--auto-answer"] });
        await rig.Advance(300);
        rig.Sim.InjectIncoming(K1, From1003, true);
        await rig.Advance(0);
        var v = rig.View();
        Assert.Equal(new CallState.Active(true, false, false), v.Call.Status);
        Assert.Equal(
            Dump.Of(new[]
            {
                new[] { "07:05:13", "call", "1001: incoming call from sip:1003@172.20.0.2 (video)" },
                new[] { "07:05:13", "call", "1001: call answered (video)" },
            }),
            Dump.Of(Lines(v.Log).TakeLast(2)));
    }

    [Fact(DisplayName = "calls the --auto-call target 2 seconds after the dialer account registers")]
    public async Task CallsTheAutoCallTargetAfterTwoSeconds()
    {
        var rig = await Rig.MakeRig(new RigOptions { ExtraArgs = ["--auto-call", "1003"] });
        await rig.Advance(300);
        Assert.Equal("1003", rig.View().Dialer.Target);
        await rig.Advance(1999);
        Assert.Equal(new CallState.Idle(), rig.View().Call.Status);
        await rig.Advance(1);
        Assert.Equal(new CallState.Dialing("1003"), rig.View().Call.Status);
        Assert.Equal(Dump.Of(new[] { new[] { "07:05:15", "call", "1001: calling 1003 (video)" } }), Dump.Of(Lines(rig.View().Log).TakeLast(1)));
    }
}
