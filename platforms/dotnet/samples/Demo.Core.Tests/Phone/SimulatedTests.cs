using System.Text.Json;
using Demo.Core.Phone;
using Demo.Core.Tests.Support;
using Xunit;

namespace Demo.Core.Tests.Phone;

// Port of platforms/expo/wise_sip_demo/src/phone/__tests__/simulated.test.ts.
public class SimulatedTests
{
    private static Account Acct(string user, string domain = "pbx.test", string password = "x") =>
        new(user, password, domain, 5060, Transport.Udp, null);

    private sealed class Rig
    {
        public ManualClock Clock { get; } = new();
        public SimulatedPhone Sim { get; }
        public List<PhoneEvent> Events { get; } = [];

        public Rig(SimulatedOptions? options = null)
        {
            options ??= new SimulatedOptions();
            options.Clock = Clock;
            options.RegisterDelayMs ??= 300;
            options.RingDelayMs ??= 500;
            options.AnswerDelayMs ??= 1500;
            Sim = new SimulatedPhone(options);
            Sim.Subscribe(Events.Add);
        }
    }

    /// <summary>An Accounts with these users (domain pbx.test), all registered.</summary>
    private static async Task<List<string>> Start(Rig r, params string[] users)
    {
        await r.Sim.CreateAccounts(new AccountsOptions(MediaMode.Synthetic));
        var ids = new List<string>();
        foreach (var user in users) ids.Add(await r.Sim.Add(Acct(user)));
        r.Clock.Advance(300);
        return ids;
    }

    /// <summary>Dials target from phone and lets the simulated far end answer (500 ms of ringing, 1500 ms to the answer).</summary>
    private static async Task<string> DialAnswered(Rig r, string phone, string target = "1003", bool video = true)
    {
        var call = await r.Sim.StartCall(phone, target, video);
        r.Clock.Advance(2000);
        return call;
    }

    private static async Task<Dictionary<string, CallInfo>> Infos(Rig r) =>
        (await r.Sim.Calls()).ToDictionary(c => c.Id);

    private static async Task<CallMode?> ModeOf(Rig r, string call) =>
        (await Infos(r)).TryGetValue(call, out var info) ? info.Mode : null;

    /// <summary>"call:1111:active", "mode:1111:private", "incoming:1111:incoming", "registration:1111:registered".</summary>
    private static string Summary(PhoneEvent e)
    {
        string User(string account) => account.Split('@')[0];
        return e switch
        {
            PhoneEvent.ModeEvent m => "mode:" + User(m.Account) + ":" + m.Mode.TsName(),
            PhoneEvent.RegistrationEvent g => "registration:" + User(g.Account) + ":" + g.Registration.GetType().Name.ToLowerInvariant(),
            PhoneEvent.IncomingEvent i => "incoming:" + User(i.Account) + ":" + i.Call.State.TsName(),
            PhoneEvent.CallEvent c => "call:" + User(c.Account) + ":" + c.Call.State.TsName(),
            _ => throw new InvalidOperationException(),
        };
    }

    private static string[] Names(IEnumerable<PhoneEvent> events) => events.Select(Summary).ToArray();

    private static IEnumerable<PhoneEvent> ModeEvents(Rig r) => r.Events.Where(e => e is PhoneEvent.ModeEvent);

    private static async Task Refused(Task task, PhoneError error)
    {
        var ex = await Assert.ThrowsAsync<PhoneException>(() => task);
        Assert.Equal(error, ex.Error);
    }

    private static CallInfo? EndedCall(Rig r, string call) =>
        r.Events.OfType<PhoneEvent.CallEvent>().Select(e => e.Call).FirstOrDefault(c => c.Id == call && c.State == CallState.Ended);

    private static CallInfo LastCall(Rig r) => ((PhoneEvent.CallEvent)r.Events[^1]).Call;

    private static PhoneEvent Registration(string account, Demo.Core.Phone.Registration registration) =>
        new PhoneEvent.RegistrationEvent(account, registration);

    // describe: registration
    [Fact(DisplayName = "registers a phone after the configured delay and says so once")]
    public async Task RegistersAfterDelay()
    {
        var r = new Rig(new SimulatedOptions { Expires = 3599 });
        await r.Sim.CreateAccounts(new AccountsOptions(MediaMode.Automatic));
        var id = await r.Sim.Add(Acct("1001"));
        Assert.Equal("1001@pbx.test", id);
        r.Clock.Advance(299);
        Assert.Empty(r.Events);
        r.Clock.Advance(1);
        Assert.Equal(Dump.Of(new[] { Registration("1001@pbx.test", new Registration.Registered(3599)) }), Dump.Of(r.Events));
        r.Clock.Advance(60_000);
        Assert.Single(r.Events);
    }

    [Fact(DisplayName = "shows a registered phone stopped after it is removed")]
    public async Task StoppedAfterRemove()
    {
        var r = new Rig();
        var a = (await Start(r, "1001"))[0];
        r.Events.Clear();
        await r.Sim.Remove(a);
        Assert.Equal(Dump.Of(new[] { Registration(a, new Registration.Stopped()) }), Dump.Of(r.Events));
    }

    [Fact(DisplayName = "keeps the failure when the stop that follows a failed registration comes")]
    public async Task KeepsFailure()
    {
        var r = new Rig(new SimulatedOptions { Registrar = _ => (403, "Forbidden") });
        var a = (await Start(r, "1001"))[0];
        Assert.Equal(Dump.Of(new[] { Registration(a, new Registration.Failed(403, "Forbidden")) }), Dump.Of(r.Events));
        await r.Sim.Remove(a);
        Assert.Single(r.Events);
    }

    [Fact(DisplayName = "keeps the loss when the stop that follows a lost registration comes")]
    public async Task KeepsLoss()
    {
        var r = new Rig();
        var a = (await Start(r, "1001"))[0];
        r.Sim.LoseRegistration(a, "timeout");
        Assert.Equal(Dump.Of(Registration(a, new Registration.Lost("timeout"))), Dump.Of(r.Events[^1]));
        var before = r.Events.Count;
        await r.Sim.Remove(a);
        Assert.Equal(before, r.Events.Count);
    }

    [Fact(DisplayName = "ends the calls of a phone whose registration is lost with registrationLost")]
    public async Task LossEndsCalls()
    {
        var r = new Rig();
        var a = (await Start(r, "1001"))[0];
        var call = await DialAnswered(r, a);
        r.Sim.LoseRegistration(a, "timeout");
        Assert.Empty(await r.Sim.Calls());
        Assert.Equal(CallEndKind.RegistrationLost, EndedCall(r, call)?.End?.Kind);
    }

    [Fact(DisplayName = "refuses a call from a phone that is not registered with notRegistered")]
    public async Task NotRegistered()
    {
        var r = new Rig();
        await r.Sim.CreateAccounts(new AccountsOptions(MediaMode.Synthetic));
        var a = await r.Sim.Add(Acct("1001"));
        await Refused(r.Sim.StartCall(a, "1003", true), PhoneError.NotRegistered);
    }

    // describe: outgoing calls
    [Fact(DisplayName = "rings and is then answered by the simulated far end")]
    public async Task RingsThenAnswered()
    {
        var r = new Rig();
        var a = (await Start(r, "1001"))[0];
        r.Events.Clear();
        var call = await r.Sim.StartCall(a, "1003", true);
        Assert.Equal("1001@pbx.test/1", call);
        var first = Assert.IsType<PhoneEvent.CallEvent>(r.Events[0]).Call;
        Assert.Equal(new CallInfo(call, a, Direction.Outgoing, "1003", first.SipCallId, CallState.Calling, null, true, false, false, CallMode.Idle), first);
        r.Clock.Advance(499);
        Assert.Equal(new[] { "call:1001:calling" }, Names(r.Events));
        r.Clock.Advance(1);
        Assert.Equal(new[] { "call:1001:calling", "call:1001:ringing" }, Names(r.Events));
        r.Clock.Advance(1499);
        Assert.Equal(2, r.Events.Count);
        r.Clock.Advance(1);
        Assert.Equal(new[] { "call:1001:calling", "call:1001:ringing", "call:1001:active", "mode:1001:private" }, Names(r.Events));
        var info = (await Infos(r))[call];
        Assert.Equal(CallState.Active, info.State);
        Assert.Equal(CallMode.Private, info.Mode);
        Assert.True(info.HasVideo);
    }

    [Fact(DisplayName = "refuses an empty target with invalidArgument")]
    public async Task EmptyTarget()
    {
        var r = new Rig();
        var a = (await Start(r, "1001"))[0];
        await Refused(r.Sim.StartCall(a, "", true), PhoneError.InvalidArgument);
    }

    [Fact(DisplayName = "ends the call as the far end decides when the far end refuses")]
    public async Task FarEndRefuses()
    {
        var r = new Rig(new SimulatedOptions { FarEnd = t => t == "1099" ? new FarEnd.Refuse(CallEndKind.Busy) : new FarEnd.Answer() });
        var a = (await Start(r, "1001"))[0];
        r.Events.Clear();
        var call = await r.Sim.StartCall(a, "1099", false);
        r.Clock.Advance(5000);
        var last = LastCall(r);
        Assert.Equal(call, last.Id);
        Assert.Equal(CallState.Ended, last.State);
        Assert.Equal(new CallEnd(CallEndKind.Busy, 486, "Busy Here", ""), last.End);
        Assert.Empty(await r.Sim.Calls());
    }

    [Fact(DisplayName = "ends a call that is hung up before the answer as cancelled")]
    public async Task CancelledBeforeAnswer()
    {
        var r = new Rig();
        var a = (await Start(r, "1001"))[0];
        var call = await r.Sim.StartCall(a, "1003", true);
        r.Clock.Advance(500);
        await r.Sim.HangUp(call);
        var last = r.Events[^1];
        var end = LastCall(r).End;
        Assert.Equal(CallEndKind.Cancelled, end?.Kind);
        Assert.Null(end?.SipStatus);
        r.Clock.Advance(10_000);
        Assert.Same(last, r.Events[^1]);
    }

    [Fact(DisplayName = "ends an answered call as localHangup when we hang up and as remoteHangup when the far end does")]
    public async Task LocalAndRemoteHangup()
    {
        var r = new Rig();
        var ids = await Start(r, "1001", "1002");
        var mine = await DialAnswered(r, ids[0]);
        var theirs = await DialAnswered(r, ids[1]);
        await r.Sim.HangUp(mine);
        r.Sim.FarHangUp(theirs);
        var ends = r.Events.OfType<PhoneEvent.CallEvent>().Where(e => e.Call.State == CallState.Ended).Select(e => (e.Call.Id, e.Call.End?.Kind)).ToList();
        Assert.Equal(new[] { (mine, (CallEndKind?)CallEndKind.LocalHangup), (theirs, (CallEndKind?)CallEndKind.RemoteHangup) }, ends);
    }

    [Fact(DisplayName = "puts the end of a call that was answered into a report line")]
    public async Task ReportLine()
    {
        var r = new Rig();
        var a = (await Start(r, "1001"))[0];
        var call = await DialAnswered(r, a, "1003", false);
        r.Clock.Advance(1000);
        await r.Sim.HangUp(call);
        Assert.Equal("ENDED reason=local-bye duration=1.0 rtp_sent=50 rtp_received=50 rtp_lost=0", LastCall(r).End?.Report);
    }

    // describe: incoming calls
    [Fact(DisplayName = "rings an injected call until it is answered, declined or hung up, however long it takes")]
    public async Task RingsUntilAnswered()
    {
        var r = new Rig();
        var a = (await Start(r, "1001"))[0];
        r.Events.Clear();
        var call = r.Sim.InjectIncoming(a, "Alice Moreau", true);
        r.Clock.Advance(3_600_000);
        Assert.Equal(new[] { "incoming:1001:incoming" }, Names(r.Events));
        var info = (await Infos(r))[call];
        Assert.Equal(Direction.Incoming, info.Direction);
        Assert.Equal("Alice Moreau", info.Remote);
        Assert.Equal(CallState.Incoming, info.State);
        Assert.True(info.HasVideo);
        Assert.Equal(CallMode.Idle, info.Mode);
    }

    [Fact(DisplayName = "answers an injected call and gives it the focus")]
    public async Task AnswerGivesFocus()
    {
        var r = new Rig();
        var a = (await Start(r, "1001"))[0];
        r.Events.Clear();
        var call = r.Sim.InjectIncoming(a, "1003", true);
        await r.Sim.Answer(call, true);
        Assert.Equal(new[] { "incoming:1001:incoming", "call:1001:active", "mode:1001:private" }, Names(r.Events));
        var info = (await Infos(r))[call];
        Assert.Equal(CallState.Active, info.State);
        Assert.True(info.HasVideo);
        Assert.Equal(CallMode.Private, info.Mode);
    }

    [Fact(DisplayName = "answers a video call without video when asked, and cannot add video to an audio call")]
    public async Task AnswerWithoutVideo()
    {
        var r = new Rig();
        var a = (await Start(r, "1001"))[0];
        var video = r.Sim.InjectIncoming(a, "1003", true);
        var audio = r.Sim.InjectIncoming(a, "1004", false);
        await r.Sim.Answer(video, false);
        await r.Sim.Answer(audio, true);
        var all = await Infos(r);
        Assert.False(all[video].HasVideo);
        Assert.False(all[audio].HasVideo);
    }

    [Fact(DisplayName = "declines an injected call as localDeclined")]
    public async Task DeclineIsLocalDeclined()
    {
        var r = new Rig();
        var a = (await Start(r, "1001"))[0];
        r.Events.Clear();
        var call = r.Sim.InjectIncoming(a, "1003", true);
        await r.Sim.Decline(call);
        Assert.Equal(new[] { "incoming:1001:incoming", "call:1001:ended" }, Names(r.Events));
        var end = LastCall(r).End;
        Assert.Equal(CallEndKind.LocalDeclined, end?.Kind);
        Assert.Null(end?.SipStatus);
        Assert.Empty(await r.Sim.Calls());
    }

    [Fact(DisplayName = "counts a hang up of a ringing call as localDeclined and a caller who gives up as missed")]
    public async Task HangUpRingingIsLocalDeclined()
    {
        var r = new Rig();
        var a = (await Start(r, "1001"))[0];
        var one = r.Sim.InjectIncoming(a, "1003", true);
        var two = r.Sim.InjectIncoming(a, "1004", true);
        await r.Sim.HangUp(one);
        r.Sim.FarHangUp(two);
        var ends = r.Events.OfType<PhoneEvent.CallEvent>().Where(e => e.Call.State == CallState.Ended).Select(e => e.Call.End?.Kind).ToList();
        Assert.Equal(new CallEndKind?[] { CallEndKind.LocalDeclined, CallEndKind.Missed }, ends);
    }

    [Fact(DisplayName = "refuses to answer or decline a call that is not ringing with wrongState")]
    public async Task AnswerNotRinging()
    {
        var r = new Rig();
        var a = (await Start(r, "1001"))[0];
        var call = r.Sim.InjectIncoming(a, "1003", true);
        await r.Sim.Answer(call, true);
        await Refused(r.Sim.Answer(call, true), PhoneError.WrongState);
        await Refused(r.Sim.Decline(call), PhoneError.WrongState);
        var outgoing = await r.Sim.StartCall(a, "1004", true);
        await Refused(r.Sim.Answer(outgoing, true), PhoneError.WrongState);
    }

    [Fact(DisplayName = "gives one incoming event and then one call event for each later change of a ringing call")]
    public async Task IncomingThenCallEvents()
    {
        var r = new Rig();
        var a = (await Start(r, "1111"))[0];
        r.Events.Clear();
        var call = r.Sim.InjectIncoming(a, "1003", true);
        await r.Sim.Answer(call, true);
        await r.Sim.HangUp(call);
        Assert.Equal(new[] { "incoming:1111:incoming", "call:1111:active", "call:1111:ended" }, Names(r.Events.Where(e => e is not PhoneEvent.ModeEvent)));
    }

    [Fact(DisplayName = "tags the events with their own account and tells two calls with the same number apart")]
    public async Task TagsEventsWithAccount()
    {
        var r = new Rig(new SimulatedOptions { Registrar = account => account.User == "1112" ? (403, "Forbidden") : null });
        var ids = await Start(r, "1111", "1112");
        var (a, b) = (ids[0], ids[1]);
        var one = r.Sim.InjectIncoming(a, "1003", true);
        var two = r.Sim.InjectIncoming(b, "1004", true);

        var registrations = r.Events.Where(e => e is PhoneEvent.RegistrationEvent).ToList();
        Assert.Equal(Dump.Of(new[]
        {
            Registration(a, new Registration.Registered(3599)),
            Registration(b, new Registration.Failed(403, "Forbidden")),
        }), Dump.Of(registrations));
        var incoming = r.Events.OfType<PhoneEvent.IncomingEvent>().ToList();
        Assert.Equal(new[] { a, b }, incoming.Select(e => e.Account));
        Assert.Empty(r.Events.OfType<PhoneEvent.CallEvent>());
        Assert.NotEqual(one, two);
        Assert.True(one.EndsWith("/1", StringComparison.Ordinal) && two.EndsWith("/1", StringComparison.Ordinal));
        Assert.Equal(new[] { a, b }, (await r.Sim.List()).Select(x => PhoneTypes.PhoneIdOf(x.User, x.Domain)));
    }

    // describe: hold, mute, DTMF and stats
    [Fact(DisplayName = "holds and resumes a call and says so with its mode and its hold flag")]
    public async Task HoldAndResume()
    {
        var r = new Rig();
        var a = (await Start(r, "1001"))[0];
        var call = await DialAnswered(r, a);
        r.Events.Clear();
        await r.Sim.Hold(call);
        Assert.Equal(new[] { "mode:1001:held", "call:1001:active" }, Names(r.Events));
        var held = (await Infos(r))[call];
        Assert.Equal(CallMode.Held, held.Mode);
        Assert.True(held.IsOnHold);
        await r.Sim.Hold(call); // held again with success (it retries SIP after a failed hold)
        r.Events.Clear();
        await r.Sim.Resume(call);
        Assert.Equal(new[] { "mode:1001:private", "call:1001:active" }, Names(r.Events));
        var resumed = (await Infos(r))[call];
        Assert.Equal(CallMode.Private, resumed.Mode);
        Assert.False(resumed.IsOnHold);
        await Refused(r.Sim.Resume(call), PhoneError.WrongState);
    }

    [Fact(DisplayName = "shows the far end holding us as a call event with isRemoteOnHold")]
    public async Task RemoteHold()
    {
        var r = new Rig();
        var a = (await Start(r, "1001"))[0];
        var call = await DialAnswered(r, a);
        r.Events.Clear();
        r.Sim.SetRemoteHold(call, true);
        Assert.Equal(new[] { "call:1001:active" }, Names(r.Events));
        Assert.True((await Infos(r))[call].IsRemoteOnHold);
        r.Sim.SetRemoteHold(call, false);
        Assert.False((await Infos(r))[call].IsRemoteOnHold);
    }

    [Fact(DisplayName = "records the digits sent and refuses others")]
    public async Task Dtmf()
    {
        var r = new Rig();
        var a = (await Start(r, "1001"))[0];
        var call = await DialAnswered(r, a);
        await r.Sim.SendDtmf(call, "12#*A");
        await r.Sim.SendDtmf(call, "D0");
        Assert.Equal("12#*AD0", r.Sim.SentDigits(call));
        await Refused(r.Sim.SendDtmf(call, "1x"), PhoneError.InvalidArgument);
        await Refused(r.Sim.SendDtmf(call, ""), PhoneError.InvalidArgument);
        var ringing = await r.Sim.StartCall(a, "1004", true);
        await Refused(r.Sim.SendDtmf(ringing, "1"), PhoneError.WrongState);
    }

    [Fact(DisplayName = "keeps the mute and camera switches of a phone and refuses an unknown phone")]
    public async Task MuteAndCamera()
    {
        var r = new Rig();
        var a = (await Start(r, "1001"))[0];
        Assert.False(r.Sim.IsMuted(a));
        Assert.True(r.Sim.IsCameraEnabled(a));
        await r.Sim.SetMuted(a, true);
        await r.Sim.SetCameraEnabled(a, false);
        Assert.True(r.Sim.IsMuted(a));
        Assert.False(r.Sim.IsCameraEnabled(a));
        await Refused(r.Sim.SetMuted("9@pbx.test", true), PhoneError.InvalidArgument);
        await Refused(r.Sim.SetCameraEnabled("9@pbx.test", true), PhoneError.InvalidArgument);
    }

    [Fact(DisplayName = "grows the counters of a video call at 50 audio and 15 video packets a second")]
    public async Task CountersGrow()
    {
        var r = new Rig();
        var a = (await Start(r, "1001"))[0];
        var call = await DialAnswered(r, a, "1003", true);
        r.Clock.Advance(2000);
        Assert.Equal(new CallStats(true, 2000, 100, 100, 0, 30, 30, 30, 30, 1, 0, 0, 30 * 800), await r.Sim.Stats(call));
        r.Clock.Advance(500);
        var later = await r.Sim.Stats(call);
        Assert.Equal(new double[] { 2500, 125, 37 }, new double[] { later!.DurationMs, later.AudioRtpSent, later.VideoRtpSent });
    }

    [Fact(DisplayName = "has no video counters on an audio call")]
    public async Task AudioCallNoVideoCounters()
    {
        var r = new Rig();
        var a = (await Start(r, "1001"))[0];
        var call = await DialAnswered(r, a, "1003", false);
        r.Clock.Advance(1000);
        var s = await r.Sim.Stats(call);
        Assert.Equal(new CallStats(false, 1000, 50, 50, 0, 0, 0, 0, 0, 0, 0, 0, 0), s);
    }

    [Fact(DisplayName = "has no counters before the answer, after the end and for a call that is not here")]
    public async Task NoCountersOutsideCall()
    {
        var r = new Rig();
        var a = (await Start(r, "1001"))[0];
        var call = await r.Sim.StartCall(a, "1003", true);
        Assert.Null(await r.Sim.Stats(call));
        r.Clock.Advance(2000);
        Assert.NotNull(await r.Sim.Stats(call));
        await r.Sim.HangUp(call);
        Assert.Null(await r.Sim.Stats(call));
        Assert.Null(await r.Sim.Stats("nobody@pbx.test/9"));
    }

    // NOT-1:1: the TS uses jest fake timers; in C# the only time source is the injected clock, so real time passing is the stand-in.
    [Fact(DisplayName = "runs without real time: nothing moves until the injected clock does")]
    public async Task NothingMovesWithoutClock()
    {
        var r = new Rig();
        var a = (await Start(r, "1001"))[0];
        var call = await r.Sim.StartCall(a, "1003", true);
        await Task.Delay(100, TestContext.Current.CancellationToken);
        Assert.Equal(CallState.Calling, (await Infos(r))[call].State);
    }

    // describe: a media profile for the counters
    [Fact(DisplayName = "starts the media late, lags what is received and counts packets per frame and bytes per packet")]
    public async Task MediaProfileLate()
    {
        var r = new Rig(new SimulatedOptions
        {
            Media = new MediaOverrides
            {
                StartDelayMs = 800, AudioLagMs = 100, VideoLagMs = 60, VideoPacketsPerFrame = 5.44, VideoBytesPerPacket = 1071,
                KeyframesSent = 2, PliSent = 1,
            },
        });
        var a = (await Start(r, "1001"))[0];
        var call = await DialAnswered(r, a, "1003", true);
        r.Clock.Advance(4000);
        // 4 s after the answer, 3.2 s of media: 160 audio packets and 48 frames sent; 3.1 s and 3.14 s arrived.
        Assert.Equal(new CallStats(true, 4000, 160, 155, 0, 261, 256, 48, 47, 2, 1, 0, 261 * 1071), await r.Sim.Stats(call));
    }

    [Fact(DisplayName = "stops the counters while the call is held, when asked to, and goes on after it is resumed")]
    public async Task PauseOnHold()
    {
        var r = new Rig(new SimulatedOptions { Media = new MediaOverrides { PauseOnHold = true } });
        var a = (await Start(r, "1001"))[0];
        var call = await DialAnswered(r, a, "1003", false);
        r.Clock.Advance(2000);
        await r.Sim.Hold(call);
        r.Clock.Advance(3000);
        var held = await r.Sim.Stats(call);
        Assert.Equal((5000d, 100L), (held!.DurationMs, held.AudioRtpSent));
        await r.Sim.Resume(call);
        r.Clock.Advance(1000);
        var after = await r.Sim.Stats(call);
        Assert.Equal((6000d, 150L), (after!.DurationMs, after.AudioRtpSent));
    }

    [Fact(DisplayName = "keeps counting while held when not asked to stop")]
    public async Task KeepsCountingWhileHeld()
    {
        var r = new Rig();
        var a = (await Start(r, "1001"))[0];
        var call = await DialAnswered(r, a, "1003", false);
        await r.Sim.Hold(call);
        r.Clock.Advance(2000);
        Assert.Equal(100, (await r.Sim.Stats(call))!.AudioRtpSent);
    }

    // describe: the Bridge: modes, merge, split, focus
    [Fact(DisplayName = "holds the first call when a second becomes active and gives the second the focus")]
    public async Task SecondCallHoldsFirst()
    {
        var r = new Rig();
        var ids = await Start(r, "1111", "1112");
        var first = await DialAnswered(r, ids[0]);
        r.Events.Clear();
        var second = await DialAnswered(r, ids[1]);
        Assert.Equal(new[] { "mode:1111:held", "mode:1112:private" }, Names(ModeEvents(r)));
        var all = await Infos(r);
        Assert.Equal((CallMode.Held, true), (all[first].Mode, all[first].IsOnHold));
        Assert.Equal((CallMode.Private, false), (all[second].Mode, all[second].IsOnHold));
    }

    [Fact(DisplayName = "merges calls of two phones with a mode event for each, and a call that ends leaves the other private")]
    public async Task MergeTwoPhones()
    {
        var r = new Rig();
        var ids = await Start(r, "1111", "1112");
        var first = await DialAnswered(r, ids[0]);
        var second = await DialAnswered(r, ids[1]);
        r.Events.Clear();
        await r.Sim.Merge([first, second]);
        Assert.Equal(new[] { "mode:1111:merged", "mode:1112:merged" }, Names(ModeEvents(r)));
        var all = await Infos(r);
        Assert.Equal((CallMode.Merged, false), (all[first].Mode, all[first].IsOnHold));
        Assert.Equal(CallMode.Merged, all[second].Mode);

        r.Events.Clear();
        r.Sim.FarHangUp(first);
        Assert.Equal(new[] { "mode:1111:idle", "call:1111:ended", "mode:1112:private" }, Names(r.Events));
        Assert.Equal(CallMode.Private, await ModeOf(r, second));
    }

    [Fact(DisplayName = "holds the active legs outside the merge group when two others are merged")]
    public async Task MergeHoldsOthers()
    {
        var r = new Rig();
        var ids = await Start(r, "1111", "1112", "1113");
        var first = await DialAnswered(r, ids[0]);
        var second = await DialAnswered(r, ids[1]);
        var third = await DialAnswered(r, ids[2]);
        Assert.Equal(CallMode.Private, await ModeOf(r, third));
        r.Events.Clear();
        await r.Sim.Merge([first, second]);
        Assert.Equal(new[] { "mode:1111:merged", "mode:1112:merged", "mode:1113:held" }, Names(ModeEvents(r)));
        var all = await Infos(r);
        Assert.Equal((CallMode.Merged, false), (all[first].Mode, all[first].IsOnHold));
        Assert.Equal((CallMode.Merged, false), (all[second].Mode, all[second].IsOnHold));
        Assert.Equal((CallMode.Held, true), (all[third].Mode, all[third].IsOnHold));
    }

    [Fact(DisplayName = "sends merge, split, focus and hold to the Bridge and throws its refusals unchanged")]
    public async Task BridgeRefusals()
    {
        var r = new Rig();
        var ids = await Start(r, "1111", "1112");
        var a = ids[0];
        var first = await DialAnswered(r, a);
        var second = await DialAnswered(r, ids[1]);

        await r.Sim.Merge([first, second]);
        await Refused(r.Sim.Hold(second), PhoneError.Merged);
        await r.Sim.Split(first);
        Assert.Equal(new CallMode?[] { CallMode.Private, CallMode.Held }, new[] { await ModeOf(r, first), await ModeOf(r, second) });
        await Refused(r.Sim.Split(first), PhoneError.NotMerged);
        await r.Sim.Focus(second);
        Assert.Equal(new CallMode?[] { CallMode.Held, CallMode.Private }, new[] { await ModeOf(r, first), await ModeOf(r, second) });
        await r.Sim.Hold(second);
        Assert.Equal(new CallMode?[] { CallMode.Held, CallMode.Held }, new[] { await ModeOf(r, first), await ModeOf(r, second) });
        await Refused(r.Sim.Merge([first]), PhoneError.NotMerged);
        await Refused(r.Sim.Merge([]), PhoneError.NotMerged);
        await Refused(r.Sim.Merge([first, first]), PhoneError.NotMerged);
        var ringing = await r.Sim.StartCall(a, "1099", true);
        // A dialled call that is not the phone's current one (its newest active call is) is noSuchCall, not wrongState.
        await Refused(r.Sim.Hold(ringing), PhoneError.NoSuchCall);
        await Refused(r.Sim.Merge([ringing, second]), PhoneError.NoSuchCall);
    }

    [Fact(DisplayName = "gives a mode to the newest active call of a phone only and calls the others idle")]
    public async Task ModeOfNewestActiveOnly()
    {
        var r = new Rig();
        var a = (await Start(r, "1111"))[0];
        var first = r.Sim.InjectIncoming(a, "1003", true);
        await r.Sim.Answer(first, true);
        var second = r.Sim.InjectIncoming(a, "1004", true);
        var before = await Infos(r);
        Assert.Equal(CallMode.Private, before[first].Mode);
        Assert.Equal(CallMode.Idle, before[second].Mode);
        r.Events.Clear();
        await r.Sim.Answer(second, true);
        var after = await Infos(r);
        Assert.Equal((CallState.Active, CallMode.Idle), (after[first].State, after[first].Mode));
        Assert.Equal(CallMode.Private, after[second].Mode);
        Assert.Equal(new[] { "mode:1111:idle", "mode:1111:private" }, Names(ModeEvents(r)));
    }

    [Fact(DisplayName = "ends a mode with its call and does not hand it to the next call")]
    public async Task ModeEndsWithCall()
    {
        var r = new Rig();
        var a = (await Start(r, "1111"))[0];
        var first = r.Sim.InjectIncoming(a, "1003", true);
        await r.Sim.Answer(first, true);
        r.Sim.FarHangUp(first);
        var next = r.Sim.InjectIncoming(a, "1004", true);
        var info = (await Infos(r))[next];
        Assert.Equal((CallState.Incoming, CallMode.Idle), (info.State, info.Mode));
        await r.Sim.Answer(next, true);
        Assert.Equal(CallMode.Private, (await Infos(r))[next].Mode);
    }

    [Fact(DisplayName = "makes a call idle before its ended event, which is its last event, and says idle only once")]
    public async Task IdleBeforeEnded()
    {
        var r = new Rig();
        var a = (await Start(r, "1111"))[0];
        var call = r.Sim.InjectIncoming(a, "1003", true);
        await r.Sim.Answer(call, true);
        r.Events.Clear();
        r.Sim.FarHangUp(call);
        r.Clock.Advance(1000);
        var own = new List<string>();
        foreach (var e in r.Events)
        {
            if (e is PhoneEvent.ModeEvent m && m.Call == call) own.Add("mode " + m.Mode.TsName());
            else if (e is PhoneEvent.CallEvent c && c.Call.Id == call) own.Add(c.Call.State.TsName() + " " + c.Call.Mode.TsName());
        }
        Assert.Equal(new[] { "mode idle", "ended idle" }, own);
    }

    [Fact(DisplayName = "keeps the private mode of a new call when the call before it ends right away")]
    public async Task KeepsPrivateOfNewCall()
    {
        for (var round = 0; round < 3; round++)
        {
            var r = new Rig();
            var a = (await Start(r, "1111"))[0];
            var one = r.Sim.InjectIncoming(a, "1003", true);
            await r.Sim.Answer(one, true);
            var two = r.Sim.InjectIncoming(a, "1004", true);
            r.Sim.FarHangUp(one);
            await r.Sim.Answer(two, true);
            Assert.Equal(CallMode.Private, await ModeOf(r, two));
            var last = r.Events.OfType<PhoneEvent.CallEvent>().Where(e => e.Call.Id == one).Last();
            Assert.Equal(CallState.Ended, last.Call.State);
        }
    }

    [Fact(DisplayName = "refuses a command on a call that ended with noSuchCall and changes nothing, also when a new call runs on the phone")]
    public async Task EndedCallIsNoSuchCall()
    {
        var r = new Rig();
        var ids = await Start(r, "1111", "1112");
        var old = await DialAnswered(r, ids[0]);
        var other = await DialAnswered(r, ids[1]);
        r.Sim.FarHangUp(old);
        var fresh = r.Sim.InjectIncoming(ids[0], "1005", true);
        await r.Sim.Answer(fresh, true);
        var before = r.Events.Count;
        async Task<CallMode?[]> Modes() => [await ModeOf(r, fresh), await ModeOf(r, other)];
        var start0 = await Modes();

        await Refused(r.Sim.Hold(old), PhoneError.NoSuchCall);
        await Refused(r.Sim.Focus(old), PhoneError.NoSuchCall);
        await Refused(r.Sim.Split(old), PhoneError.NoSuchCall);
        await Refused(r.Sim.Merge([old]), PhoneError.NoSuchCall);
        await Refused(r.Sim.Merge([other, old]), PhoneError.NoSuchCall);
        await Refused(r.Sim.Merge([old, other]), PhoneError.NoSuchCall);
        Assert.Equal(before, r.Events.Count);
        Assert.Equal(start0, await Modes());

        await r.Sim.Merge([fresh, other]);
        Assert.Equal(new CallMode?[] { CallMode.Merged, CallMode.Merged }, await Modes());
    }

    [Fact(DisplayName = "refuses a command on a call of a phone that was removed and added again with noSuchCall")]
    public async Task RemovedAndAddedPhone()
    {
        var r = new Rig();
        var a = (await Start(r, "1111"))[0];
        var old = r.Sim.InjectIncoming(a, "1003", true);
        await r.Sim.Remove(a);
        await r.Sim.Add(Acct("1111"));
        await Refused(r.Sim.Hold(old), PhoneError.NoSuchCall);
        await Refused(r.Sim.Focus(old), PhoneError.NoSuchCall);
        await Refused(r.Sim.Split(old), PhoneError.NoSuchCall);
        await Refused(r.Sim.Merge([old]), PhoneError.NoSuchCall);
    }

    [Fact(DisplayName = "lets a command name the current call of a phone and no other call of it")]
    public async Task OnlyCurrentCall()
    {
        var r = new Rig();
        var a = (await Start(r, "1111"))[0];
        var first = r.Sim.InjectIncoming(a, "1003", true);
        await r.Sim.Answer(first, true);
        var second = r.Sim.InjectIncoming(a, "1004", true);
        await r.Sim.Answer(second, true);
        await Refused(r.Sim.Hold(first), PhoneError.NoSuchCall);
        Assert.Equal(CallMode.Private, await ModeOf(r, second));
        await r.Sim.Hold(second);
        Assert.Equal(CallMode.Held, await ModeOf(r, second));
    }

    [Fact(DisplayName = "passes a call that is not active yet on as wrongState and an older call of the phone is noSuchCall")]
    public async Task NotActiveYetIsWrongState()
    {
        var r = new Rig();
        var a = (await Start(r, "1111"))[0];
        var calling = await r.Sim.StartCall(a, "1002", true);
        await Refused(r.Sim.Hold(calling), PhoneError.WrongState);
        r.Sim.InjectIncoming(a, "1007", true);
        await Refused(r.Sim.Hold(calling), PhoneError.NoSuchCall);
    }

    [Fact(DisplayName = "gives the same merge error whichever order calls with several causes stand in")]
    public async Task MergeErrorOrderIndependent()
    {
        var r = new Rig();
        var ids = await Start(r, "1111", "1112");
        var ended = await DialAnswered(r, ids[0]);
        var other = await DialAnswered(r, ids[1]);
        r.Sim.FarHangUp(ended);
        var good = r.Sim.InjectIncoming(ids[0], "1005", true);
        await r.Sim.Answer(good, true);
        const string foreign = "nobody@elsewhere/1";
        string[][] lists =
        [
            [foreign, ended], [ended, foreign], [good, foreign, ended], [foreign, good, ended], [ended, good, foreign],
            [ended, foreign, good], [other, ended, foreign], [foreign, ended, other],
        ];
        foreach (var list in lists) await Refused(r.Sim.Merge(list), PhoneError.InvalidArgument);
        string[][] noSuch = [[ended, good], [good, ended], [other, ended, good]];
        foreach (var list in noSuch) await Refused(r.Sim.Merge(list), PhoneError.NoSuchCall);
    }

    [Fact(DisplayName = "gives each phone own mode event after a merge, in the order the phones were added")]
    public async Task MergeModeEventOrder()
    {
        var r = new Rig();
        var ids = await Start(r, "1111", "1112");
        var one = r.Sim.InjectIncoming(ids[0], "1003", true);
        var two = r.Sim.InjectIncoming(ids[1], "1004", true);
        await r.Sim.Answer(two, true);
        await r.Sim.Answer(one, true);
        r.Events.Clear();
        await r.Sim.Merge([one, two]);
        var merged = r.Events.OfType<PhoneEvent.ModeEvent>().Where(e => e.Mode == CallMode.Merged).Select(e => e.Account);
        Assert.Equal(ids, merged);
    }

    // describe: accounts and stopping
    [Fact(DisplayName = "refuses unknown accounts and foreign calls as invalid and a duplicate user and domain, whatever its password")]
    public async Task InvalidAccountsAndCalls()
    {
        var r = new Rig();
        var ids = await Start(r, "1111", "1112");
        var (a, b) = (ids[0], ids[1]);
        await Refused(r.Sim.StartCall("9999@pbx.test", "1002", true), PhoneError.InvalidArgument);
        await Refused(r.Sim.Add(Acct("1111")), PhoneError.InvalidArgument);
        await Refused(r.Sim.Add(Acct("1111") with { Password = "another", Port = 5070 }), PhoneError.InvalidArgument);
        await Refused(r.Sim.Merge(["x@y/1", "x@y/1"]), PhoneError.InvalidArgument);
        Assert.Equal(new[] { a, b }, (await r.Sim.List()).Select(x => PhoneTypes.PhoneIdOf(x.User, x.Domain)));
        var call = await r.Sim.StartCall(b, "1002", false);
        var info = (await Infos(r))[call];
        Assert.Equal((b, false), (info.Account, info.HasVideo));
    }

    [Fact(DisplayName = "removes that phone only and ends its calls while the others go on")]
    public async Task RemoveEndsOnlyItsCalls()
    {
        var r = new Rig();
        var ids = await Start(r, "1111", "1112");
        var mine = await DialAnswered(r, ids[0]);
        var theirs = await DialAnswered(r, ids[1]);
        r.Events.Clear();
        await r.Sim.Remove(ids[0]);
        Assert.Equal(new[] { ids[1] }, (await r.Sim.List()).Select(x => PhoneTypes.PhoneIdOf(x.User, x.Domain)));
        Assert.Equal(CallEndKind.PhoneStopped, EndedCall(r, mine)?.End?.Kind);
        Assert.Equal(CallState.Active, (await Infos(r))[theirs].State);
        Assert.Null(await r.Sim.Stop());
        Assert.Null(await r.Sim.Stop());
    }

    [Fact(DisplayName = "refuses a call of a removed phone with noSuchCall and not invalidArgument")]
    public async Task RemovedPhoneCall()
    {
        var r = new Rig();
        var ids = await Start(r, "1111", "1112");
        var call = r.Sim.InjectIncoming(ids[0], "1003", true);
        r.Sim.InjectIncoming(ids[1], "1004", true);
        await r.Sim.Remove(ids[0]);
        Assert.Equal(new[] { ids[1] }, (await r.Sim.List()).Select(x => PhoneTypes.PhoneIdOf(x.User, x.Domain)));
        foreach (var command in new Func<Task>[] { () => r.Sim.Hold(call), () => r.Sim.Focus(call), () => r.Sim.Split(call), () => r.Sim.Merge([call]) })
        {
            await Refused(command(), PhoneError.NoSuchCall);
        }
    }

    [Fact(DisplayName = "refuses every command with stopped once the stop has begun")]
    public async Task StoppedRefusesAll()
    {
        var r = new Rig();
        var a = (await Start(r, "1111"))[0];
        var call = await r.Sim.StartCall(a, "1002", true);
        await r.Sim.Stop();
        await Refused(r.Sim.Add(Acct("9")), PhoneError.Stopped);
        await Refused(r.Sim.StartCall(a, "1002", true), PhoneError.Stopped);
        await Refused(r.Sim.Merge([call]), PhoneError.Stopped);
        await Refused(r.Sim.Split(call), PhoneError.Stopped);
        await Refused(r.Sim.Focus(call), PhoneError.Stopped);
        await Refused(r.Sim.Hold(call), PhoneError.Stopped);
        await Refused(r.Sim.Resume(call), PhoneError.Stopped);
        await Refused(r.Sim.Answer(call, true), PhoneError.Stopped);
        await Refused(r.Sim.HangUp(call), PhoneError.Stopped);
        await Refused(r.Sim.SetMuted(a, true), PhoneError.Stopped);
    }

    [Fact(DisplayName = "empties the list after a good stop after delivering what was decided before it")]
    public async Task StopEmptiesList()
    {
        var r = new Rig();
        var a = (await Start(r, "1111"))[0];
        var call = r.Sim.InjectIncoming(a, "1003", true);
        await r.Sim.Answer(call, true);
        Assert.Null(await r.Sim.Stop());
        Assert.Empty(await r.Sim.List());
        Assert.Empty(await r.Sim.Calls());
        Assert.Contains(r.Events, e => e is PhoneEvent.ModeEvent { Mode: CallMode.Private });
        var ended = r.Events.OfType<PhoneEvent.CallEvent>().First(e => e.Call.State == CallState.Ended);
        Assert.Equal(CallEndKind.PhoneStopped, ended.Call.End?.Kind);
        r.Clock.Advance(60_000);
    }

    [Fact(DisplayName = "makes a new Accounts possible after a stop and refuses a second while one runs")]
    public async Task NewAccountsAfterStop()
    {
        var r = new Rig();
        await Start(r, "1111");
        await Refused(r.Sim.CreateAccounts(new AccountsOptions(MediaMode.Synthetic)), PhoneError.InvalidArgument);
        await r.Sim.Stop();
        await r.Sim.CreateAccounts(new AccountsOptions(MediaMode.Automatic));
        await r.Sim.Add(Acct("1111"));
        Assert.Equal(new[] { "1111@pbx.test" }, (await r.Sim.List()).Select(x => PhoneTypes.PhoneIdOf(x.User, x.Domain)));
    }

    [Fact(DisplayName = "refuses every command with stopped before the Accounts is made")]
    public async Task StoppedBeforeAccounts()
    {
        var r = new Rig();
        await Refused(r.Sim.Add(Acct("1")), PhoneError.Stopped);
        Assert.Empty(await r.Sim.List());
    }

    [Fact(DisplayName = "never puts a password in an event or a call")]
    public async Task NoPasswordInEvents()
    {
        var r = new Rig();
        await r.Sim.CreateAccounts(new AccountsOptions(MediaMode.Synthetic));
        var a = await r.Sim.Add(Acct("1111", "pbx.test", "hunter2"));
        r.Clock.Advance(300);
        await DialAnswered(r, a);
        Assert.DoesNotContain("hunter2", Json(r.Events));
        Assert.DoesNotContain("hunter2", Json(await r.Sim.Calls()));
    }

    private static string Json<T>(IEnumerable<T> values) => JsonSerializer.Serialize(values.Select(v => (object?)v).ToList());

    // describe: what the native module can carry
    // NOT-1:1: the TS round-trips through JSON.parse; here every value must serialise with System.Text.Json and carry no password property.
    [Fact(DisplayName = "has only JSON values in every event, call and counter")]
    public async Task OnlyJsonValues()
    {
        var r = new Rig(new SimulatedOptions { Registrar = account => account.User == "1113" ? (403, "Forbidden") : null });
        var ids = await Start(r, "1111", "1112", "1113");
        var one = await DialAnswered(r, ids[0]);
        var two = await DialAnswered(r, ids[1]);
        r.Sim.InjectIncoming(ids[0], "Alice Moreau", false);
        await r.Sim.Merge([one, two]);
        await r.Sim.SendDtmf(one, "1");
        r.Sim.FarHangUp(one);
        await r.Sim.Remove(ids[1]);
        var json = new[]
        {
            Json(r.Events), Json(await r.Sim.Calls()), JsonSerializer.Serialize(await r.Sim.List()), JsonSerializer.Serialize(await r.Sim.Stats(two)),
        };
        foreach (var text in json) Assert.NotEmpty(text);
        foreach (var text in new[] { json[0], json[1], json[3] }) Assert.DoesNotContain("\"password\"", text, StringComparison.OrdinalIgnoreCase);
        Assert.True(r.Events.Count > 10);
    }

    [Fact(DisplayName = "gives a listener the events in order even when it sends a command from inside an event")]
    public async Task ListenerCommandInsideEvent()
    {
        var r = new Rig();
        var a = (await Start(r, "1111"))[0];
        var seen = new List<string>();
        r.Sim.Subscribe(e =>
        {
            seen.Add(Summary(e));
            if (e is PhoneEvent.IncomingEvent i) _ = r.Sim.Answer(i.Call.Id, true);
        });
        r.Sim.InjectIncoming(a, "1003", true);
        Assert.Equal(new[] { "incoming:1111:incoming", "call:1111:active", "mode:1111:private" }, seen);
    }

    [Fact(DisplayName = "stops delivering to a listener that unsubscribed")]
    public async Task Unsubscribe()
    {
        var r = new Rig();
        var seen = new List<PhoneEvent>();
        var off = r.Sim.Subscribe(seen.Add);
        await Start(r, "1111");
        var count = seen.Count;
        off();
        r.Sim.InjectIncoming("1111@pbx.test", "1003", true);
        Assert.Equal(count, seen.Count);
    }

    // describe: the preview calls of PhoneModel.installPreviewTiles
    private static readonly string[] People = ["Alice Moreau", "Bohdan Kovalenko", "Chen Wei", "Dana Okafor"];

    private static async Task<(Rig R, IReadOnlyList<string> Calls, List<CallInfo> Rows)> Preview(int count)
    {
        var r = new Rig();
        await r.Sim.CreateAccounts(new AccountsOptions(MediaMode.Synthetic));
        var calls = await r.Sim.InstallPreviewCalls(count);
        var all = await Infos(r);
        return (r, calls, calls.Select(id => all[id]).ToList());
    }

    [Fact(DisplayName = "shows the two calls state: two active incoming calls, both merged, with a picture")]
    public async Task PreviewTwo()
    {
        var (_, _, rows) = await Preview(2);
        Assert.Equal(
            new[]
            {
                ("1171@127.0.0.1", "Alice Moreau", Direction.Incoming, CallState.Active, CallMode.Merged, true, false),
                ("1172@127.0.0.1", "Bohdan Kovalenko", Direction.Incoming, CallState.Active, CallMode.Merged, true, false),
            },
            rows.Select(c => (c.Account, c.Remote, c.Direction, c.State, c.Mode, c.HasVideo, c.IsOnHold)));
    }

    [Fact(DisplayName = "shows the merged state: four calls, the third held with a picture and the fourth merged without one")]
    public async Task PreviewFour()
    {
        var (_, _, rows) = await Preview(4);
        Assert.Equal(
            new[]
            {
                ("1171@127.0.0.1", People[0], CallMode.Merged, true, false),
                ("1172@127.0.0.1", People[1], CallMode.Merged, true, false),
                ("1173@127.0.0.1", People[2], CallMode.Held, true, true),
                ("1174@127.0.0.1", People[3], CallMode.Merged, false, false),
            },
            rows.Select(c => (c.Account, c.Remote, c.Mode, c.HasVideo, c.IsOnHold)));
    }

    [Fact(DisplayName = "gives three calls with the third held")]
    public async Task PreviewThree()
    {
        var (_, _, rows) = await Preview(3);
        Assert.Equal(new[] { CallMode.Merged, CallMode.Merged, CallMode.Held }, rows.Select(c => c.Mode));
    }

    [Fact(DisplayName = "answered the calls 20, 27, 34 and 41 seconds ago")]
    public async Task PreviewAges()
    {
        var (r, calls, _) = await Preview(4);
        var ages = new List<double?>();
        foreach (var id in calls) ages.Add((await r.Sim.Stats(id))?.DurationMs);
        Assert.Equal(new double?[] { 20_000, 27_000, 34_000, 41_000 }, ages);
    }

    [Theory(DisplayName = "makes no call for a count outside 2 to 4")]
    [InlineData(0)]
    [InlineData(1)]
    [InlineData(5)]
    public async Task PreviewOutsideRange(int count)
    {
        var (r, calls, _) = await Preview(count);
        Assert.Empty(calls);
        Assert.Empty(await r.Sim.Calls());
    }

    [Fact(DisplayName = "reaches the same states by a script of commands: two calls, then a merge")]
    public async Task ScriptReachesSameStates()
    {
        var r = new Rig();
        var ids = await Start(r, "1171", "1172");
        var one = await DialAnswered(r, ids[0], "1173");
        var two = await DialAnswered(r, ids[1], "1174");
        Assert.Equal(new CallMode?[] { CallMode.Held, CallMode.Private }, new[] { await ModeOf(r, one), await ModeOf(r, two) });
        await r.Sim.Merge([one, two]);
        Assert.Equal(new CallMode?[] { CallMode.Merged, CallMode.Merged }, new[] { await ModeOf(r, one), await ModeOf(r, two) });
    }
}
