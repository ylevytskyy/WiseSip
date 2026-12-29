using WiseSip.Internal;
using WiseSip.Tests.Conformance;
using Xunit;

namespace WiseSip.Tests;

public sealed partial class AccountsTests
{
    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(10);
    private static readonly Account Alice = new("2001", "pw", "pbx.test");
    private static readonly Account Bob = new("2003", "pw", "pbx.test");

    private sealed class Rig : IAsyncDisposable
    {
        public readonly FakeBridge Bridge = new();
        public readonly FakeCore AliceCore = new() { Key = 101 };
        public readonly FakeCore BobCore = new() { Key = 102 };
        public readonly Accounts Accounts;

        public Rig()
        {
            Accounts = new Accounts(Bridge, (account, _) => account.User == "2001" ? AliceCore : BobCore, MediaOptions.Custom);
        }

        public ValueTask DisposeAsync() => Accounts.DisposeAsync();
    }

    private static async Task<AccountEvent> Next(IAsyncEnumerator<AccountEvent> events, Func<AccountEvent, bool> wanted, string what)
    {
        using var limit = new CancellationTokenSource(Patience);
        try
        {
            while (await events.MoveNextAsync().AsTask().WaitAsync(limit.Token))
            {
                if (wanted(events.Current)) return events.Current;
            }
        }
        catch (OperationCanceledException)
        {
            throw new Xunit.Sdk.XunitException($"timed out after {Patience.TotalSeconds:0} s waiting for: {what}");
        }
        throw new Xunit.Sdk.XunitException($"the stream ended while waiting for: {what}");
    }

    [Fact]
    public async Task Events_of_two_phones_that_both_have_call_1_are_each_tagged_with_their_own_account()
    {
        await using var rig = new Rig();
        Phone alice = rig.Accounts.Add(Alice);
        Phone bob = rig.Accounts.Add(Bob);
        await using IAsyncEnumerator<AccountEvent> events = rig.Accounts.Events.GetAsyncEnumerator();

        rig.AliceCore.SendRegistration(FakeCore.Registered);
        rig.BobCore.SendRegistration(FakeCore.Registered);
        rig.AliceCore.SendCall(CoreChange.Created, FakeCore.Incoming(1));
        rig.BobCore.SendCall(CoreChange.Created, FakeCore.Outgoing(1));

        var seen = new List<AccountEvent>();
        while (seen.Count(e => e.Kind == AccountEventKind.Registration) < 2 || seen.Count(e => e.Kind == AccountEventKind.Call) < 1
            || seen.Count(e => e.Kind == AccountEventKind.Incoming) < 1)
        {
            seen.Add(await Next(events, _ => true, "two registrations, two call events and an incoming"));
        }

        Assert.Equal(new[] { Alice, Bob }, seen.Where(e => e.Kind == AccountEventKind.Registration).Select(e => e.Account).OrderBy(a => a.User));
        AccountEvent incoming = Assert.Single(seen, e => e.Kind == AccountEventKind.Incoming);
        Assert.Equal(Alice, incoming.Account);
        Assert.Equal(1UL, incoming.Call!.Id);
        Assert.Equal(Alice, incoming.Call.Account);
        Call fromAlice = incoming.Call; // a ringing call gives the incoming event only (R5)
        Call fromBob = seen.Single(e => e.Kind == AccountEventKind.Call && e.Account == Bob).Call!;
        Assert.DoesNotContain(seen, e => e.Kind == AccountEventKind.Call && e.Account == Alice);
        Assert.Equal(1UL, fromAlice.Id);
        Assert.Equal(1UL, fromBob.Id);
        Assert.NotSame(fromAlice, fromBob);
        Assert.Equal(Bob, fromBob.Account);
        Assert.Equal(new[] { alice, bob }, rig.Accounts.Phones);
        Assert.Equal(new[] { Alice, Bob }, rig.Accounts.List);
    }

    [Fact]
    public async Task Bridge_modes_update_the_call_and_give_Mode_events_and_the_Bridges_refusals_are_thrown_unchanged()
    {
        await using var rig = new Rig();
        rig.Accounts.Add(Alice);
        rig.Accounts.Add(Bob);
        await using IAsyncEnumerator<AccountEvent> events = rig.Accounts.Events.GetAsyncEnumerator();
        Call a = await Established(rig, rig.AliceCore, events, Alice);
        Call b = await Established(rig, rig.BobCore, events, Bob);
        var changed = new List<string>();
        a.PropertyChanged += (_, e) => { lock (changed) changed.Add(e.PropertyName ?? ""); };

        rig.Bridge.SendMode(101, LegMode.Merged);
        AccountEvent mode = await Next(events, e => e.Kind == AccountEventKind.Mode, "a mode event");
        Assert.Equal(Alice, mode.Account);
        Assert.Equal(LegMode.Merged, mode.Mode);
        Assert.Same(a, mode.Call);
        Assert.Equal(LegMode.Merged, a.Mode);
        Assert.Equal(LegMode.Idle, b.Mode);
        await Task.Delay(100); // PropertyChanged is raised right after the event is applied, on the loop's thread
        lock (changed) Assert.Contains("Mode", changed);

        rig.Accounts.Merge(new[] { a, b });
        Assert.Equal(new (nint, ulong)[] { (101, 1), (102, 1) }, rig.Bridge.Merged);

        foreach (PhoneError error in new[] { PhoneError.Merged, PhoneError.NotMerged, PhoneError.WrongState })
        {
            rig.Bridge.Refuse("merge", error);
            rig.Bridge.Refuse("hold", error);
            rig.Bridge.Refuse("split", error);
            rig.Bridge.Refuse("focus", error);
            Assert.Equal(error, Assert.Throws<PhoneException>(() => rig.Accounts.Merge(new[] { a, b })).Error);
            Assert.Equal(error, Assert.Throws<PhoneException>(() => rig.Accounts.Hold(a)).Error);
            Assert.Equal(error, Assert.Throws<PhoneException>(() => rig.Accounts.Split(a)).Error);
            Assert.Equal(error, Assert.Throws<PhoneException>(() => rig.Accounts.Focus(b)).Error);
        }
    }

    [Fact]
    public async Task A_mode_that_comes_before_its_call_is_applied_to_the_call_when_it_is_listed()
    {
        await using var rig = new Rig();
        rig.Accounts.Add(Alice);
        await using IAsyncEnumerator<AccountEvent> events = rig.Accounts.Events.GetAsyncEnumerator();

        rig.Accounts.Phones[0].PostMode(LegMode.Private); // queued before the call's event
        rig.AliceCore.SendCall(CoreChange.Created, FakeCore.Outgoing(1));
        AccountEvent call = await Next(events, _ => true, "the registration of the call's event");
        Assert.Equal(AccountEventKind.Registration, call.Kind); // no mode event with no call came before
        call = await Next(events, _ => true, "the call event");
        Assert.Equal(AccountEventKind.Call, call.Kind);
        AccountEvent mode = await Next(events, _ => true, "the mode event");

        Assert.Equal((AccountEventKind.Mode, LegMode.Private), (mode.Kind, mode.Mode!.Value));
        Assert.Same(call.Call, mode.Call);
        Assert.Equal(LegMode.Private, call.Call!.Mode);
    }

    [Fact]
    public async Task Unknown_accounts_are_refused_and_Remove_stops_that_phone_only_and_Stop_stops_the_phones_before_the_Bridge()
    {
        var rig = new Rig();
        rig.Accounts.Add(Alice);
        rig.Accounts.Add(Bob);
        var stoppedAtBridgeStop = new List<bool>();
        rig.Bridge.OnStop = () =>
        {
            stoppedAtBridgeStop.Add(rig.AliceCore.Commands.Contains("stop"));
            stoppedAtBridgeStop.Add(rig.BobCore.Commands.Contains("stop"));
        };

        var stranger = new Account("9999", "pw", "pbx.test");
        Assert.Equal(PhoneError.InvalidArgument, Assert.Throws<PhoneException>(() => rig.Accounts.StartCall(stranger, "2003")).Error);
        Assert.Equal(PhoneError.InvalidArgument, Assert.Throws<PhoneException>(() => rig.Accounts.Add(Alice with { Password = "other" })).Error);
        Call call = rig.Accounts.StartCall(Bob, "2001");
        Assert.Contains("dial:2001:True", rig.BobCore.Commands);
        Assert.Equal(Bob, call.Account);

        await rig.Accounts.RemoveAsync(Alice);
        Assert.Contains("stop", rig.AliceCore.Commands);
        Assert.DoesNotContain("stop", rig.BobCore.Commands);
        Assert.DoesNotContain("stop", rig.Bridge.Commands);
        Assert.Equal(new[] { Bob }, rig.Accounts.List);
        Assert.Equal(PhoneError.InvalidArgument, Assert.Throws<PhoneException>(() => rig.Accounts.StartCall(Alice, "2003")).Error);

        await rig.Accounts.StopAsync();
        Assert.Equal(new[] { true, true }, stoppedAtBridgeStop);
        Assert.Contains("stop", rig.BobCore.Commands);
        Assert.Contains("stop", rig.Bridge.Commands);
        Assert.Equal(PhoneError.Stopped, Assert.Throws<PhoneException>(() => rig.Accounts.Add(Alice)).Error);
        using var limit = new CancellationTokenSource(Patience);
        await foreach (AccountEvent _ in rig.Accounts.Events.WithCancellation(limit.Token)) { } // the stream ends
    }

    [Fact]
    public async Task The_speaker_gets_the_Bridges_audio_and_the_microphone_goes_to_the_Bridge()
    {
        await using var rig = new Rig();
        await using IAsyncEnumerator<AudioFrame> speaker = rig.Accounts.Speaker.GetAsyncEnumerator();

        rig.Bridge.SendAudio(new short[] { 1, 2, 3 }, 8000);
        using var limit = new CancellationTokenSource(Patience);
        Assert.True(await speaker.MoveNextAsync().AsTask().WaitAsync(limit.Token));
        Assert.Equal(new short[] { 1, 2, 3 }, speaker.Current.Samples.ToArray());
        Assert.Equal(8000, speaker.Current.SampleRate);

        rig.Accounts.PushAudio(new short[160], 8000, 1);
        Assert.Contains("push_audio:160:8000:1", rig.Bridge.Commands);
        Assert.Equal(PhoneError.InvalidArgument, Assert.Throws<PhoneException>(() => rig.Accounts.PushAudio(new short[5], 8000, 2)).Error);
    }


    // ---- Review fixes R1 to R6 --------------------------------------------------------------------

    [Fact]
    public async Task A_phone_is_already_listed_when_its_first_event_is_told()
    {
        var core = new FakeCore { Key = 101 };
        core.SendRegistration(FakeCore.Registered); // told as soon as the phone's loop runs
        using var told = new ManualResetEventSlim();
        core.OnKey = () => told.Wait(300); // Add reads the key after it has made the phone and before it lists it
        await using var accounts = new Accounts(new FakeBridge(), (_, _) => core, MediaOptions.Custom);
        Task<(AccountEventKind, bool, bool)> reader = Task.Run(async () =>
        {
            await using IAsyncEnumerator<AccountEvent> events = accounts.Events.GetAsyncEnumerator();
            await events.MoveNextAsync();
            (AccountEventKind, bool, bool) seen = (events.Current.Kind, accounts.List.Contains(Alice), accounts.Phones.Any(p => p.Account == Alice));
            told.Set();
            return seen;
        });

        await Task.Run(() => accounts.Add(Alice));

        Assert.Equal((AccountEventKind.Registration, true, true), await reader.WaitAsync(Patience));
    }

    /// <summary>A Bridge whose stop is refused while <see cref="Refusing"/> is set, and that stops for good once it has not been.</summary>
    private sealed class RefusingBridge : IBridgeCore
    {
        public volatile bool Refusing = true;
        public volatile bool Cancelled;
        public int StopCalls;
        public event Action<nint, LegMode>? Mode { add { } remove { } }
        public event Action<ReadOnlyMemory<short>, int>? Audio { add { } remove { } }
        public void PushAudio(ReadOnlySpan<short> samples, int sampleRate, int channels) { }
        public void Focus(nint phone, ulong call) { }
        public void Merge(IReadOnlyList<(nint Phone, ulong Call)> calls) { }
        public void Split(nint phone, ulong call) { }
        public void Hold(nint phone, ulong call) { }

        public Task StopAsync()
        {
            Interlocked.Increment(ref StopCalls);
            if (Cancelled) return Task.FromCanceled(new CancellationToken(true));
            return Refusing ? Task.FromException(new PhoneException(PhoneError.WrongState, "the Bridge still has phones")) : Task.CompletedTask;
        }
    }

    [Fact]
    public async Task R1_after_stop_has_begun_every_command_fails_with_stopped_and_a_second_stop_waits_for_the_first()
    {
        var rig = new Rig();
        rig.Accounts.Add(Alice);
        rig.Accounts.Add(Bob);
        await using IAsyncEnumerator<AccountEvent> events = rig.Accounts.Events.GetAsyncEnumerator();
        Call a = await Established(rig, rig.AliceCore, events, Alice);
        Call b = await Established(rig, rig.BobCore, events, Bob);
        var release = new ManualResetEventSlim(); // not disposed: the rig's stop uses it, also when the test fails
        rig.Bridge.OnStop = () => release.Wait(Patience);

        Task first = rig.Accounts.StopAsync();
        Task second = rig.Accounts.StopAsync();
        Assert.False(first.IsCompleted);
        Assert.False(second.IsCompleted);
        var stranger = new Account("2005", "pw", "pbx.test");
        Assert.Equal(PhoneError.Stopped, Assert.Throws<PhoneException>(() => rig.Accounts.Add(stranger)).Error);
        Assert.Equal(PhoneError.Stopped, Assert.Throws<PhoneException>(() => rig.Accounts.StartCall(Alice, "2003")).Error);
        Assert.Equal(PhoneError.Stopped, (await Assert.ThrowsAsync<PhoneException>(() => rig.Accounts.DialAsync(Alice, "2003"))).Error);
        Assert.Equal(PhoneError.Stopped, Assert.Throws<PhoneException>(() => rig.Accounts.Merge(new[] { a, b })).Error);
        Assert.Equal(PhoneError.Stopped, Assert.Throws<PhoneException>(() => rig.Accounts.Split(a)).Error);
        Assert.Equal(PhoneError.Stopped, Assert.Throws<PhoneException>(() => rig.Accounts.Focus(a)).Error);
        Assert.Equal(PhoneError.Stopped, Assert.Throws<PhoneException>(() => rig.Accounts.Hold(a)).Error);
        Assert.Equal(PhoneError.Stopped, Assert.Throws<PhoneException>(() => rig.Accounts.PushAudio(new short[160], 8000, 1)).Error);
        Assert.DoesNotContain(rig.Bridge.Commands, c => c.StartsWith("merge") || c.StartsWith("split") || c.StartsWith("focus") || c.StartsWith("hold") || c.StartsWith("push_audio"));

        release.Set();
        await first.WaitAsync(Patience);
        await second.WaitAsync(Patience);
        Assert.Equal(1, rig.Bridge.Commands.Count(c => c == "stop"));
    }

    [Fact]
    public async Task R2_a_phone_that_fails_to_stop_does_not_keep_the_others_and_the_Bridge_from_stopping_and_the_first_failure_is_thrown()
    {
        var rig = new Rig();
        rig.Accounts.Add(Alice);
        rig.Accounts.Add(Bob);
        rig.AliceCore.Refuse("stop", PhoneError.Busy);

        var failure = await Assert.ThrowsAsync<PhoneException>(() => rig.Accounts.StopAsync());

        Assert.Equal(PhoneError.Busy, failure.Error);
        Assert.Contains("stop", rig.BobCore.Commands);
        Assert.Contains("stop", rig.Bridge.Commands);
    }

    [Fact]
    public async Task R2_a_Bridge_that_refuses_to_stop_is_reported_keeps_the_streams_open_and_a_later_stop_can_succeed()
    {
        var bridge = new RefusingBridge();
        var accounts = new Accounts(bridge, (_, _) => new FakeCore { Key = 101 }, MediaOptions.Custom);
        accounts.Add(Alice);
        await using IAsyncEnumerator<AccountEvent> events = accounts.Events.GetAsyncEnumerator();

        var failure = await Assert.ThrowsAsync<PhoneException>(() => accounts.StopAsync());
        Assert.Equal(PhoneError.WrongState, failure.Error);
        Task ended = Task.Run(async () => { while (await events.MoveNextAsync()) { } }); // the phone's stopped event, then the end
        Assert.NotSame(ended, await Task.WhenAny(ended, Task.Delay(300))); // the events end only when the Bridge has stopped

        bridge.Refusing = false;
        await accounts.StopAsync().WaitAsync(Patience);
        Assert.Equal(2, bridge.StopCalls);
        await ended.WaitAsync(Patience);
    }

    [Fact]
    public async Task R2_a_refused_native_Bridge_stop_throws_and_keeps_the_callback_context_until_a_stop_succeeds()
    {
        NativeBridgeCore bridge = NativeBridgeCore.Start(0);
        ICoreBridge phone = CoreBridge.Start(new Account("2001", "pw", "127.0.0.1", 9), bridge.Pointer);

        var refusal = await Assert.ThrowsAsync<PhoneException>(() => bridge.StopAsync()); // a phone still runs on it
        Assert.Equal(PhoneError.WrongState, refusal.Error);
        Assert.True(bridge.CallbackContextAlive);

        await phone.StopAsync();
        await bridge.StopAsync();
        Assert.False(bridge.CallbackContextAlive);
        await bridge.StopAsync(); // idempotent once it has succeeded
    }

    [Fact]
    public async Task R3_the_leg_mode_is_the_active_calls_only_and_a_mode_that_comes_first_waits_for_the_call_to_be_active_and_ends_with_it()
    {
        await using var rig = new Rig();
        rig.Accounts.Add(Alice);
        await using IAsyncEnumerator<AccountEvent> events = rig.Accounts.Events.GetAsyncEnumerator();
        rig.AliceCore.SendRegistration(FakeCore.Registered);

        // Two calls on one phone: the mode is the active one's, the ringing one is idle.
        rig.AliceCore.SendCall(CoreChange.Created, FakeCore.Outgoing(1));
        Call first = (await Next(events, e => e.Kind == AccountEventKind.Call, "the first call")).Call!;
        rig.AliceCore.SendCall(CoreChange.Created, FakeCore.Incoming(2));
        Call second = (await Next(events, e => e.Kind == AccountEventKind.Incoming, "the second call")).Call!;
        rig.Bridge.SendMode(101, LegMode.Private);
        await Next(events, e => e.Kind == AccountEventKind.Mode, "the mode");
        Assert.Equal(LegMode.Private, first.Mode);
        Assert.Equal(LegMode.Idle, second.Mode);

        // The active call ends: the mode ends with it, and the call that is answered next does not inherit it.
        rig.AliceCore.SendCall(CoreChange.Ended, FakeCore.Ended(FakeCore.Outgoing(1), CallEndKind.LocalHangup));
        await Next(events, e => e.Kind == AccountEventKind.Call && e.Call == first, "the first call ends");
        Assert.Equal(LegMode.Idle, first.Mode);
        rig.AliceCore.SendCall(CoreChange.Answered, FakeCore.Answered(FakeCore.Incoming(2)));
        await Next(events, e => e.Kind == AccountEventKind.Call && e.Call == second, "the second call is answered");
        Assert.Equal(LegMode.Idle, second.Mode);

        // A mode that comes while only a ringing call exists is kept for the call that becomes active.
        rig.AliceCore.SendCall(CoreChange.Ended, FakeCore.Ended(FakeCore.Answered(FakeCore.Incoming(2)), CallEndKind.RemoteHangup));
        await Next(events, e => e.Kind == AccountEventKind.Call && e.Call == second, "the second call ends");
        rig.AliceCore.SendCall(CoreChange.Created, FakeCore.Incoming(3));
        Call third = (await Next(events, e => e.Kind == AccountEventKind.Incoming, "the third call")).Call!;
        rig.Accounts.Phones[0].PostMode(LegMode.Merged); // queued before the next two events, the first of which shows that it was applied
        rig.AliceCore.SendCall(CoreChange.RemoteHeld, FakeCore.Incoming(3) with { RemoteHeld = true });
        await Next(events, e => e.Kind == AccountEventKind.Call && e.Call == third, "an event after the mode and before the answer");
        Assert.Equal(LegMode.Idle, third.Mode);
        rig.AliceCore.SendCall(CoreChange.Answered, FakeCore.Answered(FakeCore.Incoming(3)));
        await Next(events, e => e.Kind == AccountEventKind.Call && e.Call == third, "the third call is answered");
        Assert.Equal(LegMode.Merged, third.Mode);
    }

    [Fact]
    public async Task R3_a_phone_removed_and_added_again_with_the_same_handle_starts_with_no_mode()
    {
        var cores = new Queue<FakeCore>(new[] { new FakeCore { Key = 101 }, new FakeCore { Key = 101 } });
        var bridge = new FakeBridge();
        await using var accounts = new Accounts(bridge, (_, _) => cores.Dequeue(), MediaOptions.Custom);
        FakeCore first = cores.Peek();
        accounts.Add(Alice);
        await using IAsyncEnumerator<AccountEvent> events = accounts.Events.GetAsyncEnumerator();
        first.SendCall(CoreChange.Created, FakeCore.Outgoing(1));
        Call old = (await Next(events, e => e.Kind == AccountEventKind.Call, "the first call")).Call!;
        bridge.SendMode(101, LegMode.Private);
        await Next(events, e => e.Kind == AccountEventKind.Mode && e.Call == old, "the mode");
        await accounts.RemoveAsync(Alice);

        FakeCore reborn = cores.Peek();
        accounts.Add(Alice);
        reborn.SendCall(CoreChange.Created, FakeCore.Outgoing(1));
        Call call = (await Next(events, e => e.Kind == AccountEventKind.Call, "the call")).Call!;
        Assert.Equal(LegMode.Idle, call.Mode);
    }

    /// <summary>A Bridge whose merge waits until a test lets it go.</summary>
    private sealed class GatedBridge : IBridgeCore
    {
        public readonly ManualResetEventSlim Inside = new();
        public readonly ManualResetEventSlim Release = new();
        public event Action<nint, LegMode>? Mode { add { } remove { } }
        public event Action<ReadOnlyMemory<short>, int>? Audio { add { } remove { } }
        public void PushAudio(ReadOnlySpan<short> samples, int sampleRate, int channels) { }
        public void Focus(nint phone, ulong call) { }
        public void Split(nint phone, ulong call) { }
        public void Hold(nint phone, ulong call) { }

        public void Merge(IReadOnlyList<(nint Phone, ulong Call)> calls)
        {
            Inside.Set();
            Release.Wait(Patience);
        }

        public Task StopAsync() => Task.CompletedTask;
    }

    [Fact]
    public async Task R4_removal_waits_for_a_routing_command_that_has_begun_and_later_commands_see_the_phone_gone()
    {
        var bridge = new GatedBridge();
        var aliceCore = new FakeCore { Key = 101 };
        var bobCore = new FakeCore { Key = 102 };
        await using var accounts = new Accounts(bridge, (account, _) => account.User == "2001" ? aliceCore : bobCore, MediaOptions.Custom);
        accounts.Add(Alice);
        accounts.Add(Bob);
        await using IAsyncEnumerator<AccountEvent> events = accounts.Events.GetAsyncEnumerator();
        aliceCore.SendCall(CoreChange.Created, FakeCore.Outgoing(1));
        Call a = (await Next(events, e => e.Kind == AccountEventKind.Call, "alice's call")).Call!;
        bobCore.SendCall(CoreChange.Created, FakeCore.Outgoing(1));
        Call b = (await Next(events, e => e.Kind == AccountEventKind.Call, "bob's call")).Call!;

        Task merging = Task.Run(() => accounts.Merge(new[] { a, b }));
        Assert.True(bridge.Inside.Wait(Patience));
        Task removing = Task.Run(() => accounts.RemoveAsync(Alice));
        await Task.Delay(200);
        Assert.False(removing.IsCompleted, "the phone must not be freed while the Bridge command that names it runs");
        Assert.DoesNotContain("stop", aliceCore.Commands);

        bridge.Release.Set();
        await merging.WaitAsync(Patience);
        await removing.WaitAsync(Patience);
        Assert.Contains("stop", aliceCore.Commands);
        Assert.Equal(PhoneError.NoSuchCall, Assert.Throws<PhoneException>(() => accounts.Hold(a)).Error);
    }

    [Fact]
    public async Task R5_a_ringing_call_gives_one_incoming_event_then_one_call_event_per_change_and_no_event_is_dropped()
    {
        await using var rig = new Rig();
        rig.Accounts.Add(Alice);
        rig.Accounts.Add(Bob);
        await using IAsyncEnumerator<AccountEvent> events = rig.Accounts.Events.GetAsyncEnumerator();

        rig.AliceCore.SendCall(CoreChange.Created, FakeCore.Incoming(1));
        rig.AliceCore.SendCall(CoreChange.Answered, FakeCore.Answered(FakeCore.Incoming(1)));
        rig.AliceCore.SendCall(CoreChange.Ended, FakeCore.Ended(FakeCore.Answered(FakeCore.Incoming(1)), CallEndKind.LocalHangup));
        var seen = new List<AccountEvent>();
        while (seen.Count < 3) seen.Add(await Next(events, e => e.Kind != AccountEventKind.Registration, "three events of the call"));
        Assert.Equal(new[] { AccountEventKind.Incoming, AccountEventKind.Call, AccountEventKind.Call }, seen.Select(e => e.Kind));

        // Two phones, many changes each: all of them arrive.
        const int Changes = 500;
        rig.AliceCore.SendCall(CoreChange.Created, FakeCore.Outgoing(2));
        rig.BobCore.SendCall(CoreChange.Created, FakeCore.Outgoing(2));
        for (int n = 0; n < Changes; n++)
        {
            rig.AliceCore.SendCall(CoreChange.Held, FakeCore.Outgoing(2));
            rig.BobCore.SendCall(CoreChange.Held, FakeCore.Outgoing(2));
        }
        int alice = 0, bob = 0;
        while (alice < Changes + 1 || bob < Changes + 1)
        {
            AccountEvent ev = await Next(events, e => e.Kind == AccountEventKind.Call, "every change of both phones");
            if (ev.Account == Alice) alice++;
            else bob++;
        }
        Assert.Equal((Changes + 1, Changes + 1), (alice, bob));
    }

    [Fact]
    public async Task R6_a_bridge_step_on_a_phone_with_no_call_is_answered_wrong_state_like_the_Core_and_an_unexpected_one_fails()
    {
        string Scenario(string last) => $$"""
            {"name": "t", "servers": ["testproxy", "pbx"], "steps": [
              {"do": "bridge", "phones": ["a", "b"]},
              {"do": "start", "phone": "a"},
              {"do": "start", "phone": "b"},
              {{last}}
            ]}
            """;
        var runner = new ScenarioRunner(TestServer.FromEnvironment(), _ => { });
        foreach (string step in new[]
        {
            """{"do": "merge", "phones": ["a", "b"], "error": "wrong_state"}""",
            """{"do": "split", "phone": "a", "error": "wrong_state"}""",
            """{"do": "focus", "phone": "a", "error": "wrong_state"}""",
            """{"do": "bridge_hold", "phone": "a", "error": "wrong_state"}""",
        })
        {
            ScenarioOutcome outcome = await runner.RunTextAsync("r6", Scenario(step));
            Assert.True(outcome.Result == ScenarioResult.Pass, $"{step}: {outcome.Reason}");
        }
        ScenarioOutcome unexpected = await runner.RunTextAsync("r6", Scenario("""{"do": "merge", "phones": ["a", "b"]}"""));
        Assert.Equal(ScenarioResult.Fail, unexpected.Result);
        Assert.Contains("wrong_state", unexpected.Reason);
    }

    [Fact]
    public void R6_the_report_line_names_the_tone_rate_when_it_is_not_8_kHz()
    {
        Assert.Equal("CONFORMANCE x PASS", ScenarioRunner.ReportLine(new ScenarioOutcome("x", ScenarioResult.Pass)));
        Assert.Equal("CONFORMANCE x PASS tone_rate=48000", ScenarioRunner.ReportLine(new ScenarioOutcome("x", ScenarioResult.Pass, ToneRate: 48000)));
    }

    // ---- stop waits for a removal in flight -------------------------------------------------------

    /// <summary>A core whose stop waits on <see cref="Gate"/> (and then fails when <see cref="Fail"/> is set).</summary>
    private sealed class GatedCore : ICoreBridge
    {
        private readonly FakeCore _inner;
        public readonly TaskCompletionSource Gate = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public volatile bool Fail;
        public volatile bool Stopped;
        public volatile bool Asked;
        public GatedCore(FakeCore inner) => _inner = inner;
        public System.Threading.Channels.ChannelReader<CoreInput> Queue => _inner.Queue;
        public bool Post(CoreInput input) => _inner.Post(input);
        public ulong Dial(string target, bool video) => _inner.Dial(target, video);
        public void Answer(ulong call, bool video) => _inner.Answer(call, video);
        public void Decline(ulong call) => _inner.Decline(call);
        public void HangUp(ulong call) => _inner.HangUp(call);
        public void Hold(ulong call) => _inner.Hold(call);
        public void Resume(ulong call) => _inner.Resume(call);
        public void SendDtmf(ulong call, string digits) => _inner.SendDtmf(call, digits);
        public CallStats GetStats(ulong call) => _inner.GetStats(call);
        public void SetMuted(bool muted) => _inner.SetMuted(muted);
        public void SetCameraEnabled(bool enabled) => _inner.SetCameraEnabled(enabled);
        public void SetInputs(int audio, int video) => _inner.SetInputs(audio, video);
        public void SetIceServers(IReadOnlyList<IceServer> servers) => _inner.SetIceServers(servers);
        public void NetworkChanged() => _inner.NetworkChanged();

        public async Task StopAsync()
        {
            Asked = true;
            await Gate.Task.ConfigureAwait(false);
            await _inner.StopAsync().ConfigureAwait(false);
            Stopped = true;
            if (Fail) throw new PhoneException(PhoneError.Busy, "stop failed");
        }
    }

    private static (Accounts Accounts, FakeBridge Bridge, GatedCore Alice, FakeCore BobCore) GatedRig()
    {
        var bridge = new FakeBridge();
        var alice = new GatedCore(new FakeCore { Key = 101 });
        var bobCore = new FakeCore { Key = 102 };
        var accounts = new Accounts(bridge, (account, _) => account.User == "2001" ? alice : bobCore, MediaOptions.Custom);
        return (accounts, bridge, alice, bobCore);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task R17_a_stop_asks_every_phone_at_once_and_waits_for_the_removals_that_run_and_those_that_come_later(bool fails)
    {
        var cores = new List<GatedCore>();
        var bridge = new FakeBridge();
        var accounts = new Accounts(bridge, (_, _) =>
        {
            cores.Add(new GatedCore(new FakeCore { Key = 101 + cores.Count }));
            return cores[^1];
        }, MediaOptions.Custom);
        Account third = new("2005", "pw", "pbx.test");
        foreach (Account account in new[] { Alice, Bob, third }) accounts.Add(account);

        Task running = accounts.RemoveAsync(Alice);
        Task stop = accounts.StopAsync();
        await WaitFor(() => cores.All(c => c.Asked), "every phone is asked while none has stopped");
        Task later = accounts.RemoveAsync(Bob);
        cores[2].Gate.SetResult();
        cores[0].Gate.SetResult();
        await running.WaitAsync(Patience);
        await Task.Delay(200);
        Assert.False(stop.IsCompleted || later.IsCompleted, "the stop and the later removal wait for Bob's phone");
        Assert.DoesNotContain("stop", bridge.Commands);
        cores[1].Fail = fails;
        cores[1].Gate.SetResult();

        if (fails)
        {
            Assert.Equal(PhoneError.Busy, (await Assert.ThrowsAsync<PhoneException>(() => stop.WaitAsync(Patience))).Error);
            Assert.Equal(PhoneError.Busy, (await Assert.ThrowsAsync<PhoneException>(() => later.WaitAsync(Patience))).Error);
        }
        else
        {
            await stop.WaitAsync(Patience);
            await later.WaitAsync(Patience);
        }
        Assert.Contains("stop", bridge.Commands);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task R17_a_removal_that_fails_while_the_stop_closes_the_devices_is_the_failure_that_the_stop_reports(bool runsAlready)
    {
        var (accounts, bridge, alice, _) = GatedRig();
        accounts.Add(Alice);
        accounts.Add(Bob);
        alice.Fail = true;
        using var closing = new ManualResetEventSlim();
        using var close = new ManualResetEventSlim();
        Task removal = runsAlready ? accounts.RemoveAsync(Alice) : Task.CompletedTask;
        if (runsAlready) await WaitFor(() => alice.Asked, "the removal asks the phone to stop");
        int first = 0;
        accounts.CallsChanged += () =>
        {
            if (!accounts.IsStopping || Interlocked.Exchange(ref first, 1) != 0) return;
            closing.Set();
            close.Wait(Patience); // whatever makes the beginning slow
        };

        Task stop = accounts.StopAsync();
        await WaitFor(() => closing.IsSet, "the devices are closing");
        if (!runsAlready) removal = accounts.RemoveAsync(Alice);
        alice.Gate.SetResult();
        Assert.Equal(PhoneError.Busy, (await Assert.ThrowsAsync<PhoneException>(() => removal.WaitAsync(Patience))).Error);
        close.Set();

        Assert.Equal(PhoneError.Busy, (await Assert.ThrowsAsync<PhoneException>(() => stop.WaitAsync(Patience))).Error);
        Assert.Contains("stop", bridge.Commands);
    }

    [Fact]
    public async Task Stop_waits_for_a_removal_in_flight_and_stops_the_phone_before_the_Bridge()
    {
        var (accounts, bridge, alice, bobCore) = GatedRig();
        accounts.Add(Alice);
        accounts.Add(Bob);
        bool phoneStoppedFirst = false;
        bridge.OnStop = () => phoneStoppedFirst = alice.Stopped && bobCore.Commands.Contains("stop");

        Task removing = accounts.RemoveAsync(Alice);
        Task stopping = accounts.StopAsync();
        await Task.Delay(200);
        Assert.False(stopping.IsCompleted);
        Assert.DoesNotContain("stop", bridge.Commands);

        alice.Gate.SetResult();
        await stopping.WaitAsync(Patience);
        await removing.WaitAsync(Patience);
        Assert.True(phoneStoppedFirst, "the removed phone and the other one stopped before the Bridge");
        Assert.Contains("stop", bridge.Commands);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task A_second_removal_gets_the_firsts_task_and_result_and_the_account_is_not_added_again_before_it_is_over(bool fails)
    {
        var old = new GatedCore(new FakeCore { Key = 101 }) { Fail = fails };
        var cores = new Queue<ICoreBridge>(new ICoreBridge[] { old, new FakeCore { Key = 102 } });
        await using var accounts = new Accounts(new FakeBridge(), (_, _) => cores.Dequeue(), MediaOptions.Custom);
        accounts.Add(Alice);

        Task first = accounts.RemoveAsync(Alice);
        Task second = accounts.RemoveAsync(Alice with { Password = "another" }); // the same account (R10)
        PhoneError? early = Refusal(() => accounts.Add(Alice));
        bool waited = !second.IsCompleted;
        old.Gate.SetResult();
        Assert.True(waited, "the second removal was over before the phone had stopped");
        Assert.Same(first, second);
        Assert.Equal(PhoneError.InvalidArgument, early);

        if (fails) Assert.Equal(PhoneError.Busy, (await Assert.ThrowsAsync<PhoneException>(() => second.WaitAsync(Patience))).Error);
        else await second.WaitAsync(Patience);
        await accounts.RemoveAsync(Alice).WaitAsync(Patience); // nothing is there any more
        Assert.Equal(new[] { accounts.Add(Alice) }, accounts.Phones);
        Assert.Empty(cores);
    }

    [Fact]
    public async Task An_Add_that_races_two_removals_is_accepted_only_after_the_old_phone_has_stopped()
    {
        for (int round = 0; round < 200; round++)
        {
            var old = new GatedCore(new FakeCore { Key = 101 });
            var cores = new Queue<ICoreBridge>(new ICoreBridge[] { old, new FakeCore { Key = 101 } });
            bool stoppedAtStart = false;
            await using var accounts = new Accounts(new FakeBridge(), (_, _) =>
            {
                stoppedAtStart = old.Stopped;
                return cores.Dequeue();
            }, MediaOptions.Custom);
            accounts.Add(Alice);
            Task first = accounts.RemoveAsync(Alice);
            Task second = Task.Run(() => accounts.RemoveAsync(Alice));
            Task adding = Task.Run(() => SpinWait.SpinUntil(() => Refusal(() => accounts.Add(Alice)) is null, Patience));
            old.Gate.SetResult();

            await first.WaitAsync(Patience);
            await adding.WaitAsync(Patience);
            await second.WaitAsync(Patience); // the first's task, or a removal of the new phone
            Assert.True(stoppedAtStart, $"round {round}: the new phone started before the old one had stopped");
            Assert.Empty(cores);
        }
    }

    [Fact]
    public async Task A_stop_that_was_cancelled_is_tried_again()
    {
        var bridge = new RefusingBridge { Refusing = false, Cancelled = true };
        var accounts = new Accounts(bridge, (_, _) => new FakeCore { Key = 101 }, MediaOptions.Custom);
        accounts.Add(Alice);
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => accounts.StopAsync().WaitAsync(Patience));
        Assert.Equal(new[] { Alice }, accounts.List);

        bridge.Cancelled = false;
        await accounts.StopAsync().WaitAsync(Patience);
        Assert.Equal(2, bridge.StopCalls);
        Assert.Empty(accounts.List);
        await accounts.StopAsync().WaitAsync(Patience); // a good stop is not repeated
        Assert.Equal(2, bridge.StopCalls);
        using var limit = new CancellationTokenSource(Patience);
        await foreach (AccountEvent _ in accounts.Events.WithCancellation(limit.Token)) { } // the stream ends
    }

    [Fact]
    public async Task A_removal_that_fails_is_the_failure_stop_reports_and_the_Bridge_still_stops()
    {
        var (accounts, bridge, alice, bobCore) = GatedRig();
        alice.Fail = true;
        accounts.Add(Alice);
        accounts.Add(Bob);

        Task removing = accounts.RemoveAsync(Alice);
        Task stopping = accounts.StopAsync();
        await Task.Delay(200);
        alice.Gate.SetResult();

        var failure = await Assert.ThrowsAsync<PhoneException>(() => stopping.WaitAsync(Patience));
        Assert.Equal(PhoneError.Busy, failure.Error);
        await Assert.ThrowsAsync<PhoneException>(() => removing.WaitAsync(Patience));
        Assert.Contains("stop", bridge.Commands);
        Assert.Contains("stop", bobCore.Commands);
    }

    // ---- The end of a call is its last notice and its last event ----------------------------------

    /// <summary>Every notice of a call, with the state and the mode it had when the notice came.</summary>
    private sealed class Notices
    {
        private readonly List<(string Name, CallState State, LegMode Mode)> _seen = new();
        public Notices(Call call) => call.PropertyChanged += (_, e) => { lock (_seen) _seen.Add((e.PropertyName ?? "", call.State, call.Mode)); };
        public IReadOnlyList<(string Name, CallState State, LegMode Mode)> Seen { get { lock (_seen) return _seen.ToArray(); } }
    }

    /// <summary>
    /// Adds the phone on a thread of the pool, as the conformance runner does: with no SynchronizationContext its notices are raised on
    /// its own thread, in order (xunit's context runs what is posted to it on several threads at once).
    /// </summary>
    private static Task<Phone> AddOffContext(Rig rig) => Task.Run(() => rig.Accounts.Add(Alice));

    private static async Task<Call> Private(Rig rig, IAsyncEnumerator<AccountEvent> events)
    {
        Call call = await Established(rig, rig.AliceCore, events, Alice);
        rig.AliceCore.SendCall(CoreChange.Answered, FakeCore.Answered(FakeCore.Outgoing(1)));
        await Next(events, e => e.Kind == AccountEventKind.Call, "the answer");
        rig.Bridge.SendMode(101, LegMode.Private);
        await Next(events, e => e.Kind == AccountEventKind.Mode, "the private mode");
        Assert.Equal(LegMode.Private, call.Mode);
        return call;
    }

    private static readonly CallSnapshot OverNow = FakeCore.Ended(FakeCore.Answered(FakeCore.Outgoing(1)), CallEndKind.RemoteHangup);

    [Fact]
    public async Task When_the_end_comes_before_the_Bridges_idle_the_ended_state_is_the_calls_last_notice_and_its_mode_is_idle_by_then()
    {
        await using var rig = new Rig();
        await AddOffContext(rig);
        await using IAsyncEnumerator<AccountEvent> events = rig.Accounts.Events.GetAsyncEnumerator();
        Call call = await Private(rig, events);
        var notices = new Notices(call);

        rig.AliceCore.SendCall(CoreChange.Ended, OverNow with { Video = false });
        AccountEvent idle = await Next(events, _ => true, "the call's idle mode");
        await Next(events, e => e.Kind == AccountEventKind.Call && e.Call == call, "the end"); // told after the notices
        rig.Bridge.SendMode(101, LegMode.Idle);
        await Task.Delay(100); // the time the Bridge's idle needs to be a notice, if it can

        Assert.Equal(("State", CallState.Ended, LegMode.Idle), notices.Seen[^1]);
        Assert.Equal(new[] { "End", "HasVideo", "Mode", "State" }, notices.Seen.Select(n => n.Name).Order());
        Assert.Equal((AccountEventKind.Mode, LegMode.Idle), (idle.Kind, idle.Mode!.Value));
        Assert.Same(call, idle.Call);
    }

    [Fact]
    public async Task An_end_that_comes_while_a_mode_is_being_told_waits_for_it_so_it_stays_the_calls_last_notice_and_event()
    {
        using var telling = new ManualResetEventSlim(); // before the rig: disposed after it, when no handler runs any more
        using var release = new ManualResetEventSlim();
        await using var rig = new Rig();
        await AddOffContext(rig);
        await using IAsyncEnumerator<AccountEvent> events = rig.Accounts.Events.GetAsyncEnumerator();
        Call call = await Private(rig, events);
        // The first subscriber holds the mode's notice up; the second one, which records, has not been told of it yet.
        call.PropertyChanged += (_, e) =>
        {
            if (e.PropertyName != nameof(Call.Mode)) return;
            telling.Set();
            release.Wait(Patience);
        };
        var notices = new Notices(call);

        rig.Bridge.SendMode(101, LegMode.Idle);
        Assert.True(telling.Wait(Patience));
        rig.AliceCore.SendCall(CoreChange.Ended, OverNow);
        await Task.Delay(300); // the time the end needs to overtake the mode, if it can
        release.Set();
        AccountEvent first = await Next(events, _ => true, "the first of the mode and the end");
        AccountEvent last = await Next(events, _ => true, "the second of the mode and the end");

        Assert.Equal(new[] { "Mode", "End", "State" }, notices.Seen.Select(n => n.Name));
        Assert.Equal(("State", CallState.Ended, LegMode.Idle), notices.Seen[^1]);
        Assert.Equal((AccountEventKind.Mode, AccountEventKind.Call), (first.Kind, last.Kind));
        Assert.Same(call, last.Call);
    }

    [Fact]
    public async Task A_phones_stop_waits_for_the_mode_being_told_and_a_later_mode_is_neither_an_event_nor_a_notice()
    {
        using var telling = new ManualResetEventSlim(); // before the rig: disposed after it, when no handler runs any more
        using var release = new ManualResetEventSlim();
        await using var rig = new Rig();
        Phone alice = await AddOffContext(rig);
        await using IAsyncEnumerator<AccountEvent> events = rig.Accounts.Events.GetAsyncEnumerator();
        Call call = await Private(rig, events);
        call.PropertyChanged += (_, _) =>
        {
            telling.Set();
            release.Wait(Patience);
        };
        var notices = new Notices(call);

        rig.Bridge.SendMode(101, LegMode.Held);
        Assert.True(telling.Wait(Patience));
        Task stopping = alice.StopAsync();
        bool stoppedTooEarly = await Task.WhenAny(stopping, Task.Delay(300)) == stopping;
        release.Set();
        await stopping.WaitAsync(Patience);
        Assert.False(stoppedTooEarly, "the phone had stopped while a notice of its call was still being told");
        await Next(events, e => e.Kind == AccountEventKind.Mode && e.Mode == LegMode.Held, "the held mode");

        rig.Bridge.SendMode(101, LegMode.Merged);
        await rig.Accounts.StopAsync().WaitAsync(Patience);
        while (await events.MoveNextAsync()) Assert.NotEqual(AccountEventKind.Mode, events.Current.Kind); // no mode event has no call (R13)
        Assert.Equal("Mode", Assert.Single(notices.Seen).Name);
        Assert.Equal(LegMode.Held, call.Mode);
    }

    // ---- R12: a phone the app stopped itself ------------------------------------------------------

    /// <summary>
    /// The real Bridge, counting the commands that reach it. While <see cref="Freed"/> says so the phones are gone: the command is
    /// counted in <see cref="OnFreed"/> and not made (the Core would read freed memory).
    /// </summary>
    private sealed class SpyBridge(NativeBridgeCore real) : IBridgeCore
    {
        public int Made, OnFreed;
        public Func<bool> Freed = static () => false;
        public Action Before = static () => { };
        public event Action<nint, LegMode>? Mode { add => real.Mode += value; remove => real.Mode -= value; }
        public event Action<ReadOnlyMemory<short>, int>? Audio { add => real.Audio += value; remove => real.Audio -= value; }

        private void Make(Action command)
        {
            Interlocked.Increment(ref Made);
            Before();
            if (Freed()) Interlocked.Increment(ref OnFreed);
            else command();
            if (Freed()) Interlocked.Increment(ref OnFreed); // freed while the command ran
        }

        public int Pushed;
        public Action BeforePush = static () => { };

        public void PushAudio(ReadOnlySpan<short> samples, int sampleRate, int channels)
        {
            BeforePush();
            Interlocked.Increment(ref Pushed);
            real.PushAudio(samples, sampleRate, channels);
        }

        public void Focus(nint phone, ulong call) => Make(() => real.Focus(phone, call));
        public void Split(nint phone, ulong call) => Make(() => real.Split(phone, call));
        public void Hold(nint phone, ulong call) => Make(() => real.Hold(phone, call));
        public void Merge(IReadOnlyList<(nint Phone, ulong Call)> calls) => Make(() => real.Merge(calls));
        public Task StopAsync() => real.StopAsync();
    }

    /// <summary>Accounts on the real library and the test proxy, with users no other test registers, and two far ends that answer.</summary>
    private sealed class RealRig : IAsyncDisposable
    {
        private static readonly TestServer Server = TestServer.FromEnvironment();
        private readonly List<Phone> _far = new();
        public readonly SpyBridge Spy;
        public readonly NativeBridgeCore Native;
        public readonly System.Collections.Concurrent.ConcurrentQueue<(nint Phone, LegMode Mode)> Modes = new(); // as the Core told them
        public volatile Action<nint, LegMode> OnMode = static (_, _) => { };
        public readonly Accounts Accounts;

        public RealRig(uint toneHz = 0, MediaOptions media = MediaOptions.Synthetic)
        {
            NativeBridgeCore real = Native = NativeBridgeCore.Start(toneHz);
            Spy = new SpyBridge(real);
            real.Mode += (phone, mode) =>
            {
                Modes.Enqueue((phone, mode));
                OnMode(phone, mode); // on the Core's thread, before the accounts see the mode
            };
            Accounts = new Accounts(Spy, (account, _) => CoreBridge.Start(account, real.Pointer), media);
        }

        public static Account User(string user) => new(user, "x", Server.Host, Server.Port);

        public async Task<Phone> FarEnd(string user, bool video = false)
        {
            Phone far = await Phone.RegisterAsync(User(user), MediaOptions.Synthetic).WaitAsync(Patience);
            _far.Add(far);
            IAsyncEnumerator<Call> ringing = far.IncomingCalls.GetAsyncEnumerator();
            _ = Task.Run(async () => { while (await ringing.MoveNextAsync()) ringing.Current.Answer(video); });
            return far;
        }

        public async Task<(Phone Phone, Call Call)> Call(string user, string target, bool video = false)
        {
            Phone phone = await Task.Run(() => Accounts.Add(User(user))); // no context: its handlers run on its loop
            Assert.Equal(RegistrationState.Registered, (await phone.Settled.WaitAsync(Patience)).State);
            return (phone, await Accounts.DialAsync(User(user), target, video).WaitAsync(Patience));
        }

        public async ValueTask DisposeAsync()
        {
            await Task.Run(() => Accounts.StopAsync()).WaitAsync(Patience); // a command that hangs must fail its test, not hang the run
            foreach (Phone far in _far) await far.DisposeAsync();
        }
    }

    private static PhoneError? Refusal(Action command)
    {
        try
        {
            command();
            return null;
        }
        catch (PhoneException e)
        {
            return e.Error;
        }
    }

    [Fact]
    public async Task R12_routing_a_call_of_a_phone_the_app_stopped_is_stopped_and_no_native_call_is_made()
    {
        await using var rig = new RealRig();
        await rig.FarEnd("8102");
        await rig.FarEnd("8104");
        (Phone phone, Call old) = await rig.Call("8101", "8102");
        (_, Call live) = await rig.Call("8103", "8104");
        Assert.Null(Refusal(() => rig.Accounts.Focus(old))); // the rig is real: the Core takes the command
        Assert.Equal(1, rig.Spy.Made);

        await phone.StopAsync().WaitAsync(Patience);
        rig.Spy.Freed = () => true;
        PhoneError?[] answers =
        {
            Refusal(() => rig.Accounts.Focus(old)), Refusal(() => rig.Accounts.Hold(old)), Refusal(() => rig.Accounts.Split(old)),
            Refusal(() => rig.Accounts.Merge(new[] { live, old })),
        };
        int made = rig.Spy.Made;
        rig.Spy.Freed = () => false;

        Assert.Equal(Enumerable.Repeat<PhoneError?>(PhoneError.Stopped, 4), answers);
        Assert.Equal(1, made);
        Assert.Null(Refusal(() => rig.Accounts.Focus(live))); // the other phone goes on
    }

    [Fact]
    public async Task R12_the_stop_of_a_phone_waits_for_a_routing_command_that_has_begun()
    {
        using var inside = new ManualResetEventSlim(); // before the rig: disposed after it, when no handler runs any more
        using var release = new ManualResetEventSlim();
        await using var rig = new RealRig();
        await rig.FarEnd("8102");
        (Phone phone, Call call) = await rig.Call("8101", "8102");
        rig.Spy.Before = () =>
        {
            inside.Set();
            release.Wait(Patience);
        };

        Task<PhoneError?> focusing = Task.Run(() => Refusal(() => rig.Accounts.Focus(call)));
        Assert.True(inside.Wait(Patience));
        Task stopping = Task.Run(() => phone.StopAsync());
        rig.Spy.Freed = () => stopping.IsCompleted;
        bool early = await Task.WhenAny(stopping, Task.Delay(1500)) == stopping; // a real stop takes far less
        release.Set();

        Assert.Null(await focusing.WaitAsync(Patience));
        await stopping.WaitAsync(Patience);
        Assert.False(early, "the phone was freed under the command");
        Assert.Equal((1, 0), (rig.Spy.Made, rig.Spy.OnFreed));
        Assert.Equal(PhoneError.Stopped, Refusal(() => rig.Accounts.Focus(call)));
        Assert.Equal(1, rig.Spy.Made);
    }

    [Fact]
    public async Task R12_a_stop_that_races_the_routing_commands_never_frees_the_phone_under_one()
    {
        await using var rig = new RealRig();
        await rig.FarEnd("8102");
        for (int round = 0; round < 25; round++)
        {
            (Phone phone, Call call) = await rig.Call("8101", "8102");
            Task? stop = null;
            rig.Spy.Freed = () => Volatile.Read(ref stop) is { IsCompleted: true };
            using var routed = new CountdownEvent(1);
            Task<PhoneError?> routing = Task.Run(() =>
            {
                PhoneError? answer = Refusal(() => rig.Accounts.Focus(call));
                routed.Signal();
                var clock = System.Diagnostics.Stopwatch.StartNew();
                while (answer != PhoneError.Stopped && clock.Elapsed < Patience) answer = Refusal(() => rig.Accounts.Focus(call));
                return answer;
            });
            Assert.True(routed.Wait(Patience));
            Thread.SpinWait(round * 200);
            Volatile.Write(ref stop, phone.StopAsync());

            Assert.Equal(PhoneError.Stopped, await routing.WaitAsync(Patience));
            await stop.WaitAsync(Patience);
            int made = rig.Spy.Made;
            Assert.Equal(PhoneError.Stopped, Refusal(() => rig.Accounts.Focus(call)));
            Assert.Equal((made, 0), (rig.Spy.Made, rig.Spy.OnFreed));
            rig.Spy.Freed = static () => false;
            await rig.Accounts.RemoveAsync(RealRig.User("8101")).WaitAsync(Patience);
        }
    }

    [Fact]
    public async Task R12_a_merge_that_names_a_call_twice_counts_it_once_and_does_not_hang()
    {
        await using var rig = new RealRig();
        await rig.FarEnd("8102");
        await rig.FarEnd("8104");
        (_, Call a) = await rig.Call("8101", "8102");
        (_, Call b) = await rig.Call("8103", "8104");
        await WaitFor(() => a.Mode == LegMode.Held && b.Mode == LegMode.Private, "both calls in the Bridge");
        Task<PhoneError?> Merge(params Call[] calls) => Task.Run(() => Refusal(() => rig.Accounts.Merge(calls))).WaitAsync(Patience);

        Assert.Equal(PhoneError.NotMerged, await Merge(a, a));
        Assert.Null(await Merge(a, b, a));
        await WaitFor(() => a.Mode == LegMode.Merged && b.Mode == LegMode.Merged, "both calls merged");
        Assert.Equal(2, rig.Spy.Made);
        Assert.Null(Refusal(() => rig.Accounts.Split(a))); // nothing is left held
    }

    [Fact]
    public async Task R12_merges_in_opposite_orders_at_the_same_time_do_not_hang_also_when_one_of_their_phones_stops()
    {
        await using var rig = new RealRig();
        await rig.FarEnd("8102");
        await rig.FarEnd("8104");
        (_, Call a) = await rig.Call("8101", "8102");
        (Phone phone, Call b) = await rig.Call("8103", "8104");
        bool Merges(params Call[] calls) => Enumerable.Range(0, 3000).All(_ => Refusal(() => rig.Accounts.Merge(calls)) is null);
        Assert.Equal(new[] { true, true }, await Task.WhenAll(Task.Run(() => Merges(a, b)), Task.Run(() => Merges(b, a, b))).WaitAsync(Patience));

        Task? stop = null;
        rig.Spy.Freed = () => Volatile.Read(ref stop) is { IsCompleted: true };
        using var merging = new CountdownEvent(2);
        PhoneError? UntilRefused(params Call[] calls)
        {
            PhoneError? answer = Refusal(() => rig.Accounts.Merge(calls));
            merging.Signal();
            var clock = System.Diagnostics.Stopwatch.StartNew();
            // While the phone stops, the Core ends its call before the phone is freed; the commands are refused from the start of the stop.
            while (answer is null && clock.Elapsed < Patience) answer = Refusal(() => rig.Accounts.Merge(calls));
            return answer;
        }
        Task<PhoneError?[]> both = Task.WhenAll(Task.Run(() => UntilRefused(a, b)), Task.Run(() => UntilRefused(b, a, b)));
        Assert.True(merging.Wait(Patience));
        Volatile.Write(ref stop, Task.Run(() => phone.StopAsync()));

        Assert.Equal(new PhoneError?[] { PhoneError.Stopped, PhoneError.Stopped }, await both.WaitAsync(Patience));
        await stop.WaitAsync(Patience);
        Assert.Equal(0, rig.Spy.OnFreed);
        Assert.Null(await Task.Run(() => Refusal(() => rig.Accounts.Focus(a))).WaitAsync(Patience));
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task R12_a_merge_that_waits_for_a_phone_that_is_being_stopped_is_refused_and_nothing_hangs(bool alsoRemoved)
    {
        using var stopping = new ManualResetEventSlim(); // before the rig: disposed after it, when no handler runs any more
        using var release = new ManualResetEventSlim();
        await using var rig = new Rig();
        rig.Accounts.Add(Alice);
        Phone bob = rig.Accounts.Add(Bob);
        await using IAsyncEnumerator<AccountEvent> events = rig.Accounts.Events.GetAsyncEnumerator();
        Call a = await Established(rig, rig.AliceCore, events, Alice);
        Call b = await Established(rig, rig.BobCore, events, Bob);
        rig.BobCore.OnStopAsked = () => // the phone's lock is held
        {
            stopping.Set();
            release.Wait(Patience);
        };

        Task stop = Task.Run(() => bob.StopAsync());
        Assert.True(stopping.Wait(Patience));
        Task<PhoneError?> merge = Task.Run(() => Refusal(() => rig.Accounts.Merge(new[] { a, b }))); // it waits for Bob's phone
        await Task.Delay(200);
        bool waited = !merge.IsCompleted;
        Task removal = alsoRemoved ? Task.Run(() => rig.Accounts.RemoveAsync(Bob)) : Task.CompletedTask; // it waits for the merge
        await Task.Delay(100);
        release.Set();

        await Task.WhenAll(merge, stop, removal).WaitAsync(Patience);
        Assert.True(waited, "the merge did not wait for the phone");
        Assert.Equal(PhoneError.Stopped, await merge);
        Assert.DoesNotContain(rig.Bridge.Commands, Routing);
        Assert.Equal(1, rig.BobCore.Commands.Count(c => c == "stop"));
    }

    // ---- R14: video -------------------------------------------------------------------------------

    [Fact]
    public async Task R14_with_synthetic_media_the_video_calls_of_both_accounts_send_pictures_on_the_real_library()
    {
        await using var rig = new RealRig();
        foreach ((string user, string target) in new[] { ("8101", "8102"), ("8103", "8104") })
        {
            Phone far = await rig.FarEnd(target, video: true);
            await rig.Call(user, target, video: true);
            using var limit = new CancellationTokenSource(Patience);
            await using IAsyncEnumerator<VideoFrame> pictures = far.Calls.Single().VideoFrames.GetAsyncEnumerator(limit.Token);
            Assert.True(await pictures.MoveNextAsync(), "the far end got no picture"); // cancelled when none comes in time
            using VideoFrame picture = pictures.Current;
            Assert.Equal((640, 480), (picture.Width, picture.Height));
        }
    }

    // ---- R9: the right call -----------------------------------------------------------------------

    private static bool Routing(string command) =>
        new[] { "focus", "split", "hold", "merge" }.Any(name => command.StartsWith(name, StringComparison.Ordinal));

    /// <summary>Each routing command that names the call, the merges with it among good ones too.</summary>
    private static PhoneError?[] EveryCommand(Accounts accounts, Call call, Call good) => new[]
    {
        Refusal(() => accounts.Focus(call)), Refusal(() => accounts.Hold(call)), Refusal(() => accounts.Split(call)),
        Refusal(() => accounts.Merge(new[] { call, good })), Refusal(() => accounts.Merge(new[] { good, call })),
    };

    private static readonly PhoneError?[] NoSuchCallEach = Enumerable.Repeat<PhoneError?>(PhoneError.NoSuchCall, 5).ToArray();

    [Fact]
    public async Task R9_a_command_on_an_ended_call_is_refused_and_does_not_act_on_the_phones_new_call_nor_on_the_good_calls_of_the_merge()
    {
        await using var rig = new Rig();
        rig.Accounts.Add(Alice);
        rig.Accounts.Add(Bob);
        await using IAsyncEnumerator<AccountEvent> events = rig.Accounts.Events.GetAsyncEnumerator();
        Call old = await Established(rig, rig.AliceCore, events, Alice);
        Call good = await Established(rig, rig.BobCore, events, Bob);
        rig.AliceCore.SendCall(CoreChange.Ended, OverNow);
        await Next(events, e => e.Call == old, "the end");
        Assert.Equal(NoSuchCallEach, EveryCommand(rig.Accounts, old, good)); // no other call on the phone

        rig.AliceCore.SendCall(CoreChange.Created, FakeCore.Outgoing(2));
        Call now = (await Next(events, e => e.Kind == AccountEventKind.Call, "the new call")).Call!;
        Assert.Equal(NoSuchCallEach, EveryCommand(rig.Accounts, old, good));
        Assert.DoesNotContain(rig.Bridge.Commands, Routing);

        Assert.Equal(new PhoneError?[5], EveryCommand(rig.Accounts, now, good));
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task R9_a_command_on_a_call_of_a_phone_that_was_removed_is_refused_also_when_the_account_is_back_with_the_same_handle(bool addedAgain)
    {
        var cores = new Queue<FakeCore>(new[] { new FakeCore { Key = 101 }, new FakeCore { Key = 102 }, new FakeCore { Key = 101 } });
        var bridge = new FakeBridge();
        await using var accounts = new Accounts(bridge, (_, _) => cores.Dequeue(), MediaOptions.Custom);
        FakeCore first = cores.Peek();
        accounts.Add(Alice);
        FakeCore second = cores.Peek();
        accounts.Add(Bob);
        await using IAsyncEnumerator<AccountEvent> events = accounts.Events.GetAsyncEnumerator();
        first.SendCall(CoreChange.Created, FakeCore.Outgoing(1));
        Call old = (await Next(events, e => e.Kind == AccountEventKind.Call, "alice's call")).Call!;
        second.SendCall(CoreChange.Created, FakeCore.Outgoing(1));
        Call good = (await Next(events, e => e.Kind == AccountEventKind.Call, "bob's call")).Call!;
        await accounts.RemoveAsync(Alice);
        if (addedAgain)
        {
            FakeCore reborn = cores.Peek();
            accounts.Add(Alice);
            reborn.SendCall(CoreChange.Created, FakeCore.Outgoing(1));
            Call now = (await Next(events, e => e.Kind == AccountEventKind.Call && e.Call != old, "alice's new call")).Call!;
            Assert.Equal(old.Id, now.Id);
        }

        Assert.Equal(NoSuchCallEach, EveryCommand(accounts, old, good));
        Assert.DoesNotContain(bridge.Commands, Routing);
    }

    [Fact]
    public async Task R9_the_current_call_is_the_newest_active_one_else_the_newest_that_has_not_ended_for_which_the_Core_answers()
    {
        await using var rig = new Rig();
        rig.Accounts.Add(Alice);
        await using IAsyncEnumerator<AccountEvent> events = rig.Accounts.Events.GetAsyncEnumerator();
        async Task<Call> Tell(CallSnapshot call)
        {
            rig.AliceCore.SendCall(CoreChange.Created, call);
            return (await Next(events, e => e.Call?.Id == call.Id && e.Kind is AccountEventKind.Call or AccountEventKind.Incoming, $"call {call.Id}")).Call!;
        }
        PhoneError?[] Focus(params Call[] calls) => calls.Select(c => Refusal(() => rig.Accounts.Focus(c))).ToArray();
        rig.Bridge.Refuse("focus", PhoneError.WrongState); // the answer of the Core, when a command reaches it

        Call first = await Tell(FakeCore.Outgoing(1));
        Call second = await Tell(FakeCore.Incoming(2));
        Assert.Equal(new PhoneError?[] { PhoneError.NoSuchCall, PhoneError.WrongState }, Focus(first, second)); // none is active: the newest
        await Tell(FakeCore.Answered(FakeCore.Outgoing(1)));
        Assert.Equal(new PhoneError?[] { PhoneError.WrongState, PhoneError.NoSuchCall }, Focus(first, second)); // the active one
        await Tell(FakeCore.Answered(FakeCore.Incoming(2)));
        Assert.Equal(new PhoneError?[] { PhoneError.NoSuchCall, PhoneError.WrongState }, Focus(first, second)); // both are active: the newest
        await Tell(FakeCore.Ended(FakeCore.Answered(FakeCore.Incoming(2)), CallEndKind.RemoteHangup));
        Assert.Equal(new PhoneError?[] { PhoneError.WrongState, PhoneError.NoSuchCall }, Focus(first, second));
        Assert.Equal(new[] { "focus:101/2", "focus:101/1", "focus:101/2", "focus:101/1" }, rig.Bridge.Commands.Where(Routing));
    }

    [Fact]
    public async Task R9_on_an_ended_call_stopped_comes_first_while_its_phone_is_listed_then_no_such_call_and_stopped_again_once_the_accounts_stop()
    {
        await using var rig = new Rig();
        Phone alice = rig.Accounts.Add(Alice);
        rig.Accounts.Add(Bob);
        await using IAsyncEnumerator<AccountEvent> events = rig.Accounts.Events.GetAsyncEnumerator();
        Call old = await Established(rig, rig.AliceCore, events, Alice);
        Call good = await Established(rig, rig.BobCore, events, Bob);
        rig.AliceCore.SendCall(CoreChange.Ended, OverNow);
        await old.WaitEndedAsync().WaitAsync(Patience);
        PhoneError?[] Each(PhoneError error) => Enumerable.Repeat<PhoneError?>(error, 5).ToArray();

        Assert.Equal(Each(PhoneError.NoSuchCall), EveryCommand(rig.Accounts, old, good));
        await alice.StopAsync().WaitAsync(Patience);
        Assert.Equal(Each(PhoneError.Stopped), EveryCommand(rig.Accounts, old, good));
        await rig.Accounts.RemoveAsync(Alice).WaitAsync(Patience);
        Assert.Equal(Each(PhoneError.NoSuchCall), EveryCommand(rig.Accounts, old, good));
        Assert.Equal(PhoneError.InvalidArgument, Refusal(() => rig.Accounts.StartCall(Alice, "2003")));
        Assert.Equal(PhoneError.InvalidArgument, (await Assert.ThrowsAsync<PhoneException>(() => rig.Accounts.DialAsync(Alice, "2003"))).Error);
        await rig.Accounts.StopAsync().WaitAsync(Patience);
        Assert.Equal(Each(PhoneError.Stopped), EveryCommand(rig.Accounts, old, good));
        Assert.DoesNotContain(rig.Bridge.Commands, Routing);
    }

    [Fact]
    public async Task R9_a_call_of_a_phone_that_never_belonged_to_the_accounts_is_an_invalid_argument()
    {
        await using var rig = new Rig();
        rig.Accounts.Add(Bob);
        await using IAsyncEnumerator<AccountEvent> own = rig.Accounts.Events.GetAsyncEnumerator();
        Call good = await Established(rig, rig.BobCore, own, Bob);
        await using var plain = new Phone(new FakeCore { Key = 103 }, MediaOptions.Custom, Alice);
        await using var other = new Rig();
        other.Accounts.Add(Alice);
        await using IAsyncEnumerator<AccountEvent> events = other.Accounts.Events.GetAsyncEnumerator();
        Call foreign = await Established(other, other.AliceCore, events, Alice);

        PhoneError?[] refused = Enumerable.Repeat<PhoneError?>(PhoneError.InvalidArgument, 5).ToArray();
        Assert.Equal(refused, EveryCommand(rig.Accounts, foreign, good));
        Assert.Equal(refused, EveryCommand(rig.Accounts, plain.StartCall("2003"), good));
        Assert.DoesNotContain(rig.Bridge.Commands, Routing);
    }

    private static IEnumerable<T[]> Orders<T>(IReadOnlyList<T> of, int length) =>
        length == 0
            ? new[] { Array.Empty<T>() }
            : of.SelectMany((first, n) => Orders(of.Where((_, other) => other != n).ToList(), length - 1).Select(rest => rest.Prepend(first).ToArray()));

    [Fact]
    public async Task Merge_errors_come_as_invalid_argument_then_stopped_then_no_such_call_wherever_the_calls_are_in_the_list()
    {
        var bridge = new FakeBridge();
        var cores = new Dictionary<string, FakeCore>();
        await using var accounts = new Accounts(bridge, (account, _) => cores[account.User] = new FakeCore { Key = 101 + cores.Count }, MediaOptions.Custom);
        async Task<(Phone Phone, Call Call)> Up(string user)
        {
            Phone phone = accounts.Add(new Account(user, "pw", "pbx.test"));
            cores[user].SendCall(CoreChange.Answered, FakeCore.Answered(FakeCore.Outgoing(1)));
            await WaitFor(() => phone.ActiveCall is { State: CallState.Active }, $"the call of {user}");
            return (phone, phone.Calls.Single());
        }
        await using var other = new Rig();
        Phone others = other.Accounts.Add(Alice);
        other.AliceCore.SendCall(CoreChange.Answered, FakeCore.Answered(FakeCore.Outgoing(1)));
        await WaitFor(() => others.ActiveCall is not null, "the call of the other accounts");
        await using var plain = new Phone(new FakeCore { Key = 999 }, MediaOptions.Custom, Alice);
        (Phone stopped, Call ofStopped) = await Up("stopped");
        (Phone stoppedEnded, Call endedOfStopped) = await Up("stopped, its call ended");
        (Phone _, Call ofRemoved) = await Up("removed");
        (Phone stoppedRemoved, Call ofStoppedRemoved) = await Up("stopped, then removed");
        (Phone _, Call ended) = await Up("ended");
        (Phone replacing, Call notCurrent) = await Up("not current");
        (Phone _, Call good) = await Up("good");
        (Phone _, Call good2) = await Up("good too");
        cores["stopped, its call ended"].SendCall(CoreChange.Ended, OverNow);
        cores["ended"].SendCall(CoreChange.Ended, OverNow);
        cores["not current"].SendCall(CoreChange.Answered, FakeCore.Answered(FakeCore.Outgoing(2)));
        await WaitFor(() => endedOfStopped.State == CallState.Ended && ended.State == CallState.Ended && replacing.Calls.Count(c => c.State == CallState.Active) == 2, "the changes");
        await stopped.StopAsync().WaitAsync(Patience);
        await stoppedEnded.StopAsync().WaitAsync(Patience);
        await stoppedRemoved.StopAsync().WaitAsync(Patience);
        await accounts.RemoveAsync(new Account("removed", "pw", "pbx.test")).WaitAsync(Patience);
        await accounts.RemoveAsync(new Account("stopped, then removed", "pw", "pbx.test")).WaitAsync(Patience);

        (string Name, Call Call, PhoneError? Error)[] kinds =
        {
            ("foreign", others.Calls.Single(), PhoneError.InvalidArgument), ("of a plain phone", plain.StartCall("2003"), PhoneError.InvalidArgument),
            ("stopped", ofStopped, PhoneError.Stopped), ("stopped and ended", endedOfStopped, PhoneError.Stopped),
            ("removed", ofRemoved, PhoneError.NoSuchCall), ("stopped, then removed", ofStoppedRemoved, PhoneError.NoSuchCall),
            ("ended", ended, PhoneError.NoSuchCall), ("not current", notCurrent, PhoneError.NoSuchCall),
            ("good", good, null), ("good too", good2, null),
        };
        PhoneError?[] first = { PhoneError.InvalidArgument, PhoneError.Stopped, PhoneError.NoSuchCall };
        bridge.Refuse("merge", PhoneError.WrongState); // the Core's own error, when a merge reaches it
        var wrong = new List<string>();
        int checkedLists = 0;
        void Check(bool all)
        {
            foreach ((string Name, Call Call, PhoneError? Error)[] list in Orders(kinds, 2).Concat(Orders(kinds, 3)))
            {
                int before = bridge.Commands.Count;
                PhoneError? expected = all ? PhoneError.Stopped : first.FirstOrDefault(e => list.Any(k => k.Error == e)) ?? PhoneError.WrongState;
                PhoneError? got = Refusal(() => accounts.Merge(list.Select(k => k.Call).ToArray()));
                int made = bridge.Commands.Count - before;
                checkedLists++;
                if (got != expected || made != (expected == PhoneError.WrongState ? 1 : 0))
                    wrong.Add($"[{string.Join(", ", list.Select(k => k.Name))}]: {got} with {made} commands, not {expected}");
            }
        }

        Check(all: false);
        Assert.True(wrong.Count == 0, $"{wrong.Count} of {checkedLists} lists: {string.Join("; ", wrong.Take(12))}");
        Assert.Equal((10 * 9) + (10 * 9 * 8), checkedLists);

        using var held = new Hold();
        cores["good"].StopHeld = held.Task;
        Task stop = accounts.StopAsync();
        Check(all: true);
        held.Release();
        await stop.WaitAsync(Patience);
        Check(all: true);
        Assert.True(wrong.Count == 0, $"once the stop has begun, {wrong.Count} lists: {string.Join("; ", wrong.Take(12))}");
    }

    [Fact]
    public async Task R9_after_a_dial_the_old_call_is_refused_and_the_new_one_taken_though_the_old_ones_end_is_not_told_yet()
    {
        using var telling = new ManualResetEventSlim(); // before the rig: disposed after it, when no handler runs any more
        using var release = new ManualResetEventSlim();
        await using var rig = new Rig();
        await AddOffContext(rig);
        await using IAsyncEnumerator<AccountEvent> events = rig.Accounts.Events.GetAsyncEnumerator();
        rig.AliceCore.SendCall(CoreChange.Created, FakeCore.Incoming(0));
        Call old = (await Next(events, e => e.Kind == AccountEventKind.Incoming, "the old call")).Call!;
        rig.AliceCore.SendCall(CoreChange.Answered, FakeCore.Answered(FakeCore.Incoming(0)));
        await Next(events, e => e.Call == old, "the answer");
        old.PropertyChanged += (_, _) =>
        {
            telling.Set();
            release.Wait(Patience);
        };
        rig.AliceCore.SendCall(CoreChange.Held, FakeCore.Answered(FakeCore.Incoming(0)) with { Held = true });
        Assert.True(telling.Wait(Patience)); // the end is behind this notice
        rig.AliceCore.SendCall(CoreChange.Ended, FakeCore.Ended(FakeCore.Answered(FakeCore.Incoming(0)), CallEndKind.RemoteHangup));
        Call now = rig.Accounts.StartCall(Alice, "2003"); // the Core takes it: the old call is over

        PhoneError? onOld = Refusal(() => rig.Accounts.Focus(old));
        bool untouched = !rig.Bridge.Commands.Any(Routing);
        PhoneError? onNow = Refusal(() => rig.Accounts.Focus(now));
        release.Set();

        Assert.Equal((PhoneError.NoSuchCall, true, null), (onOld, untouched, onNow));
    }

    [Theory]
    [InlineData("listed, then ended")]
    [InlineData("ended and never listed before")]
    [InlineData("over before the dial returns")]
    public async Task R9_a_dial_that_an_older_incoming_call_beat_does_not_keep_that_call_refused(string how)
    {
        // An incoming call takes its id before the phone knows of it. A dial accepted in between has a newer id, and the Core ends it.
        await using var rig = new Rig();
        Phone alice = await AddOffContext(rig);
        rig.AliceCore.Dial("2009", false); // takes id 1, as the incoming call does
        void Tell()
        {
            rig.AliceCore.SendCall(CoreChange.Created, FakeCore.Incoming(1));
            if (how != "ended and never listed before") rig.AliceCore.SendCall(CoreChange.Created, FakeCore.Outgoing(2));
            rig.AliceCore.SendCall(CoreChange.Ended, FakeCore.Ended(FakeCore.Outgoing(2), CallEndKind.Cancelled));
        }
        if (how == "over before the dial returns")
        {
            rig.AliceCore.OnDial = () =>
            {
                Tell();
                SpinWait.SpinUntil(() => alice.Calls.Any(c => c.Id == 2 && c.State == CallState.Ended), Patience);
            };
        }
        Call dialled = rig.Accounts.StartCall(Alice, "2003");
        if (how != "over before the dial returns") Tell();
        Assert.Equal(CallEndKind.Cancelled, (await dialled.WaitEndedAsync().WaitAsync(Patience)).Kind);
        Call live = alice.Calls.Single(c => c.Id == 1);
        rig.Bridge.Refuse("focus", PhoneError.WrongState);
        Assert.Equal(PhoneError.WrongState, Refusal(() => rig.Accounts.Focus(live))); // it rings: the Core answers
        rig.Bridge.Accept("focus");

        rig.AliceCore.SendCall(CoreChange.Answered, FakeCore.Answered(FakeCore.Incoming(1)));
        rig.Bridge.SendMode(101, LegMode.Private);
        await WaitFor(() => live is { State: CallState.Active, Mode: LegMode.Private }, "the live call");

        Assert.Null(Refusal(() => rig.Accounts.Focus(live)));
        Assert.Equal(PhoneError.NoSuchCall, Refusal(() => rig.Accounts.Focus(dialled)));
    }

    [Fact]
    public async Task R9_a_late_dial_beside_an_active_call_takes_neither_its_place_nor_its_mode()
    {
        await using var rig = new Rig();
        Phone alice = await AddOffContext(rig);
        await using IAsyncEnumerator<AccountEvent> events = rig.Accounts.Events.GetAsyncEnumerator();
        Call live = await Private(rig, events);
        rig.AliceCore.SendCall(CoreChange.Created, FakeCore.Outgoing(2));
        Call late = (await Next(events, e => e.Kind != AccountEventKind.Registration, "the late dial")).Call!;
        Assert.Equal((live, LegMode.Private, LegMode.Idle), (alice.ActiveCall, live.Mode, late.Mode));
        Assert.Equal(PhoneError.NoSuchCall, Refusal(() => rig.Accounts.Focus(late)));
        rig.AliceCore.SendCall(CoreChange.Ended, FakeCore.Ended(FakeCore.Outgoing(2), CallEndKind.Cancelled));
        AccountEvent end = await Next(events, e => e.Kind != AccountEventKind.Registration, "its end"); // and no mode event before it

        Assert.Equal((AccountEventKind.Call, late), (end.Kind, end.Call));
        Assert.Equal((live, LegMode.Private), (alice.ActiveCall, live.Mode));
        Assert.Null(Refusal(() => rig.Accounts.Focus(live)));
    }

    // ---- One queue for a phone's events and modes --------------------------------------------------

    [Fact]
    public async Task A_phones_events_and_modes_are_applied_in_the_order_the_Core_told_them()
    {
        int lost = 0;
        for (int round = 0; round < 800; round++)
        {
            var rig = new Rig();
            Phone alice = rig.Accounts.Add(Alice);
            rig.AliceCore.SendCall(CoreChange.Answered, FakeCore.Answered(FakeCore.Outgoing(1)));
            rig.Bridge.SendMode(101, LegMode.Private);
            await WaitFor(() => alice.Calls is [{ Mode: LegMode.Private }], "the first call's mode");

            rig.AliceCore.SendCall(CoreChange.Ended, OverNow); // the Core's order: each mode after the event it belongs to
            rig.Bridge.SendMode(101, LegMode.Idle);
            rig.AliceCore.SendCall(CoreChange.Created, FakeCore.Outgoing(2));
            rig.AliceCore.SendCall(CoreChange.Answered, FakeCore.Answered(FakeCore.Outgoing(2)));
            rig.Bridge.SendMode(101, LegMode.Private);
            await rig.Accounts.StopAsync().WaitAsync(Patience); // all that came before is applied

            var modes = new List<(ulong, LegMode)>();
            await foreach (AccountEvent e in rig.Accounts.Events)
            {
                if (e.Kind == AccountEventKind.Mode) modes.Add((e.Call!.Id, e.Mode!.Value));
            }
            if (!modes.SequenceEqual(new[] { (1UL, LegMode.Private), (1UL, LegMode.Idle), (2UL, LegMode.Private) })) lost++;
        }
        Assert.Equal(0, lost);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task A_mode_told_while_its_phone_is_being_added_is_kept_also_when_the_handle_is_that_of_a_phone_the_app_stopped(bool reused)
    {
        var bridge = new FakeBridge();
        var cores = new Queue<FakeCore>(new[] { new FakeCore { Key = 101 }, new FakeCore { Key = 101 } });
        bool early = false;
        await using var accounts = new Accounts(bridge, (_, _) =>
        {
            FakeCore core = cores.Dequeue();
            if (early) bridge.SendMode(101, LegMode.Private); // the Core may tell it before ws_phone_start has returned
            return core;
        }, MediaOptions.Custom);
        if (reused) await accounts.Add(Bob).StopAsync().WaitAsync(Patience);
        FakeCore added = cores.Peek();
        early = true;

        Phone alice = accounts.Add(Alice);
        added.SendCall(CoreChange.Answered, FakeCore.Answered(FakeCore.Outgoing(1)));

        await WaitFor(() => alice.Calls is [{ Mode: LegMode.Private }], "the early mode");
        if (reused)
        {
            await accounts.RemoveAsync(Bob).WaitAsync(Patience); // the handle is Alice's now
            bridge.SendMode(101, LegMode.Held);
            await WaitFor(() => alice.Calls[0].Mode == LegMode.Held, "a mode after the removal of the stopped phone");
        }
    }

    [Fact]
    public async Task A_mode_told_of_a_phone_that_was_removed_does_not_reach_the_next_phone_with_its_handle()
    {
        for (int round = 0; round < 200; round++)
        {
            var bridge = new FakeBridge();
            var cores = new Queue<FakeCore>(new[] { new FakeCore { Key = 101 }, new FakeCore { Key = 101 } });
            await using var accounts = new Accounts(bridge, (_, _) => cores.Dequeue(), MediaOptions.Custom);
            accounts.Add(Alice);
            FakeCore next = cores.Peek();
            Task removal = accounts.RemoveAsync(Alice);
            bridge.SendMode(101, LegMode.Private); // the old phone's, before its stop has returned
            await removal.WaitAsync(Patience);
            Phone phone = accounts.Add(Alice);
            next.SendCall(CoreChange.Answered, FakeCore.Answered(FakeCore.Outgoing(1)));
            await phone.StopAsync().WaitAsync(Patience);

            Assert.Equal(LegMode.Idle, Assert.Single(phone.Calls).Mode);
        }
    }

    [Fact]
    public async Task The_callback_of_a_mode_does_not_wait_for_a_routing_command_that_runs_nor_for_a_handler()
    {
        await using var rig = new Rig();
        await AddOffContext(rig);
        await using IAsyncEnumerator<AccountEvent> events = rig.Accounts.Events.GetAsyncEnumerator();
        Call call = await Private(rig, events);
        int told = 0;
        rig.Bridge.OnRoute = () => // inside the command the locks of the accounts and of the phone are held
        {
            if (Task.Run(() => rig.Bridge.SendMode(101, LegMode.Held)).Wait(TimeSpan.FromSeconds(2))) told++;
        };
        Assert.Null(Refusal(() => rig.Accounts.Focus(call)));
        Assert.Equal(1, told);

        await Next(events, e => e.Mode == LegMode.Held, "the mode that came during the command");
        var release = new ManualResetEventSlim();
        call.PropertyChanged += (_, _) => release.Wait(Patience);
        rig.Bridge.SendMode(101, LegMode.Private);
        await WaitFor(() => call.Mode == LegMode.Private, "the mode whose notice is held up");
        Task more = Task.Run(() => // the events of the phone come on a thread of their own: neither callback waits
        {
            rig.AliceCore.SendCall(CoreChange.Held, FakeCore.Answered(FakeCore.Outgoing(1)) with { Held = true });
            rig.Bridge.SendMode(101, LegMode.Held);
        });
        bool returned = await Task.WhenAny(more, Task.Delay(2000)) == more;
        release.Set();
        Assert.True(returned, "a callback waited for a handler");
    }

    [Fact]
    public async Task R9_a_command_does_not_wait_for_a_dial_and_names_its_own_call_to_the_Core()
    {
        using var dialling = new ManualResetEventSlim(); // before the rig: disposed after it, when no handler runs any more
        using var release = new ManualResetEventSlim();
        await using var rig = new Rig();
        await AddOffContext(rig);
        await using IAsyncEnumerator<AccountEvent> events = rig.Accounts.Events.GetAsyncEnumerator();
        rig.AliceCore.SendCall(CoreChange.Created, FakeCore.Incoming(0));
        Call old = (await Next(events, e => e.Kind == AccountEventKind.Incoming, "the old call")).Call!;
        rig.AliceCore.OnDial = () => // the Core has the new call, the SDK has not its id
        {
            dialling.Set();
            release.Wait(Patience);
        };

        Task<Call> dial = Task.Run(() => rig.Accounts.StartCall(Alice, "2003"));
        Assert.True(dialling.Wait(Patience));
        rig.Bridge.Refuse("focus", PhoneError.NoSuchCall); // the Core's answer: the new call is the phone's
        Task<PhoneError?> focus = Task.Run(() => Refusal(() => rig.Accounts.Focus(old)));
        bool returned = await Task.WhenAny(focus, Task.Delay(2000)) == focus;
        release.Set();
        await dial.WaitAsync(Patience);

        Assert.True(returned, "the command waited for the dial");
        Assert.Equal(PhoneError.NoSuchCall, await focus);
        Assert.Equal("focus:101/0", Assert.Single(rig.Bridge.Commands, Routing));
    }

    // ---- R10: identity ----------------------------------------------------------------------------

    [Fact]
    public async Task R10_an_account_is_its_user_and_domain_nothing_else()
    {
        await using var rig = new Rig();
        rig.Accounts.Add(Alice);
        rig.Accounts.Add(Bob);
        Account same = new(Alice.User, "another", Alice.Domain, 5999, Transport.Tcp, "proxy.test");

        Assert.Equal(PhoneError.InvalidArgument, Refusal(() => rig.Accounts.Add(same)));
        Assert.Equal(Alice, rig.Accounts.StartCall(same, "2003").Account);
        using var cts = new CancellationTokenSource();
        Task<Call> dial = rig.Accounts.DialAsync(same, "2004", ct: cts.Token);
        Assert.Contains("dial:2004:True", rig.AliceCore.Commands);
        cts.Cancel();
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => dial.WaitAsync(Patience));
        Assert.Equal(PhoneError.InvalidArgument, Refusal(() => rig.Accounts.StartCall(same with { Domain = "other.test" }, "2003")));
        await rig.Accounts.RemoveAsync(same with { Domain = "other.test" });
        Assert.Equal(new[] { Alice, Bob }, rig.Accounts.List);

        await rig.Accounts.RemoveAsync(same);
        Assert.Equal(new[] { Bob }, rig.Accounts.List);
        Assert.Contains("stop", rig.AliceCore.Commands);
    }

    // ---- R11: after stop --------------------------------------------------------------------------

    /// <summary>What the stream has told and not been read, and whether it has ended; it waits for nothing.</summary>
    private static (List<AccountEvent> Told, bool Ended) ReadNow(IAsyncEnumerator<AccountEvent> events, ref ValueTask<bool>? pending)
    {
        var told = new List<AccountEvent>();
        while (true)
        {
            ValueTask<bool> next = pending ?? events.MoveNextAsync();
            pending = null;
            if (!next.IsCompleted)
            {
                pending = next.Preserve();
                return (told, false);
            }
            if (!next.Result) return (told, true);
            told.Add(events.Current);
        }
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task R11_after_a_good_stop_the_lists_are_empty_and_the_events_have_ended_and_until_then_they_have_not(bool refusedFirst)
    {
        var rig = new Rig();
        Phone alice = rig.Accounts.Add(Alice);
        rig.Accounts.Add(Bob);
        IAsyncEnumerator<AccountEvent> events = rig.Accounts.Events.GetAsyncEnumerator();
        Call call = await Established(rig, rig.AliceCore, events, Alice);
        var told = new List<AccountEvent>();
        ValueTask<bool>? pending = null;
        if (refusedFirst)
        {
            rig.Bridge.Refuse("stop", PhoneError.WrongState);
            Assert.Equal(PhoneError.WrongState, (await Assert.ThrowsAsync<PhoneException>(() => rig.Accounts.StopAsync().WaitAsync(Patience))).Error);
            Assert.Equal(new[] { Alice, Bob }, rig.Accounts.List);
            await Task.Delay(200);
            (List<AccountEvent> soFar, bool ended) = ReadNow(events, ref pending);
            Assert.False(ended, "the stream ended though the Bridge still runs");
            told.AddRange(soFar);
            rig.Bridge.Accept("stop");
        }
        else
        {
            rig.AliceCore.SendCall(CoreChange.Ended, OverNow); // decided before the stop
        }
        int changed = 0, phonesSeen = -1;
        rig.Accounts.CallsChanged += () =>
        {
            changed++;
            phonesSeen = rig.Accounts.Phones.Count;
        };

        await rig.Accounts.StopAsync().WaitAsync(Patience);

        Assert.Empty(rig.Accounts.List);
        Assert.Empty(rig.Accounts.Phones);
        Assert.True(changed > 0 && phonesSeen == 0, "who follows the phones was not told that they are gone");
        if (pending is { } waiting && !waiting.IsCompleted) await waiting.AsTask().WaitAsync(Patience); // its end is told on the pool
        (List<AccountEvent> rest, bool over) = ReadNow(events, ref pending);
        Assert.True(over, "the stream had not ended when the stop returned");
        told.AddRange(rest);
        Assert.Contains(told, e => e.Account == Bob && e.Registration is { State: RegistrationState.Stopped });
        if (!refusedFirst) Assert.Contains(told, e => e.Kind == AccountEventKind.Call && e.Call == call);
        Assert.Equal(CallState.Ended, refusedFirst ? CallState.Ended : call.State);
        Assert.Equal(new[] { call }, alice.Calls); // the phone itself still says what it had
        await rig.Accounts.StopAsync().WaitAsync(Patience);
        await rig.Accounts.RemoveAsync(Alice);
    }

    // ---- R13: end order ---------------------------------------------------------------------------

    [Theory]
    [InlineData("the end, then idle")]
    [InlineData("idle, then the end")]
    [InlineData("the end only")]
    public async Task R13_one_idle_event_naming_the_call_comes_before_its_ended_event_whichever_the_Core_told_first(string order)
    {
        await using var rig = new Rig();
        await AddOffContext(rig);
        await using IAsyncEnumerator<AccountEvent> events = rig.Accounts.Events.GetAsyncEnumerator();
        Call call = await Private(rig, events);

        if (order == "idle, then the end")
        {
            rig.Bridge.SendMode(101, LegMode.Idle);
            await WaitFor(() => call.Mode == LegMode.Idle, "the idle mode");
        }
        rig.AliceCore.SendCall(CoreChange.Ended, OverNow);
        await call.WaitEndedAsync().WaitAsync(Patience);
        if (order == "the end, then idle") rig.Bridge.SendMode(101, LegMode.Idle);
        await Task.Delay(100); // the time a late event of the mode needs
        await rig.Accounts.StopAsync().WaitAsync(Patience);

        var told = new List<AccountEvent>();
        while (await events.MoveNextAsync()) told.Add(events.Current);
        Assert.Equal(
            new[] { (AccountEventKind.Mode, call, (LegMode?)LegMode.Idle), (AccountEventKind.Call, call, null) },
            told.Where(e => e.Kind != AccountEventKind.Registration).Select(e => (e.Kind, e.Call!, e.Mode)));
    }

    [Fact]
    public async Task R13_a_call_whose_mode_is_idle_at_its_end_gives_no_mode_event()
    {
        await using var rig = new Rig();
        rig.Accounts.Add(Alice);
        await using IAsyncEnumerator<AccountEvent> events = rig.Accounts.Events.GetAsyncEnumerator();
        await Established(rig, rig.AliceCore, events, Alice);
        rig.AliceCore.SendCall(CoreChange.Ended, OverNow);
        await rig.Accounts.StopAsync().WaitAsync(Patience);

        while (await events.MoveNextAsync()) Assert.NotEqual(AccountEventKind.Mode, events.Current.Kind);
    }

    private static async Task WaitFor(Func<bool> condition, string what)
    {
        var clock = System.Diagnostics.Stopwatch.StartNew();
        while (!condition())
        {
            if (clock.Elapsed > Patience) throw new Xunit.Sdk.XunitException($"timed out waiting for: {what}");
            await Task.Delay(5);
        }
    }

    private static async Task<Call> Established(Rig rig, FakeCore core, IAsyncEnumerator<AccountEvent> events, Account account)
    {
        core.SendRegistration(FakeCore.Registered);
        core.SendCall(CoreChange.Created, FakeCore.Outgoing(1));
        AccountEvent ev = await Next(events, e => e.Kind == AccountEventKind.Call && e.Account == account, "the call event");
        return ev.Call!;
    }
}
