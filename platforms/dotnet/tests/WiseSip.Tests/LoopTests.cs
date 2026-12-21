using System.Collections.Concurrent;
using WiseSip.Internal;
using Xunit;

namespace WiseSip.Tests;

/// <summary>A phone's one loop and the app's handlers: what throws, what blocks, what is awaited, and what is told when a stop or the Core fails.</summary>
public sealed class LoopTests
{
    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(10);
    private static readonly Account Alice = new("2001", "pw", "pbx.test");
    private static readonly CallSnapshot Live = FakeCore.Answered(FakeCore.Outgoing(1));
    private static readonly CallSnapshot Over = FakeCore.Ended(Live, CallEndKind.RemoteHangup);

    /// <summary>One thread that runs what is posted to it in order, as a UI thread does; what a post throws is said to the log.</summary>
    private sealed class UiContext : SynchronizationContext, IDisposable
    {
        private readonly BlockingCollection<(SendOrPostCallback Run, object? State)> _posts = new();

        public UiContext(Action<Exception> unhandled) => new Thread(() =>
        {
            foreach ((SendOrPostCallback run, object? state) in _posts.GetConsumingEnumerable())
            {
                try { run(state); }
                catch (Exception e) { unhandled(e); }
            }
        }) { IsBackground = true }.Start();

        public override void Post(SendOrPostCallback d, object? state) => _posts.Add((d, state));

        public void Dispose() => _posts.CompleteAdding();
    }

    /// <summary>A context whose Post throws while <see cref="Gone"/> is set, as one whose thread has ended may.</summary>
    private sealed class DyingContext : SynchronizationContext
    {
        public volatile bool Gone;
        public string Reason { get; init; } = "the context is gone";

        public override void Post(SendOrPostCallback d, object? state)
        {
            if (Gone) throw new InvalidOperationException(Reason);
            base.Post(d, state);
        }
    }

    private static async Task Eventually(Func<bool> condition, string what)
    {
        var clock = System.Diagnostics.Stopwatch.StartNew();
        while (!condition())
        {
            if (clock.Elapsed > Patience) throw new Xunit.Sdk.XunitException($"timed out waiting for: {what}");
            await Task.Delay(5);
        }
    }

    private sealed record Rig(Accounts Accounts, FakeBridge Bridge, FakeCore Core, Phone Phone, Call Call);

    /// <summary>One account with an active, private call, its phone made on <paramref name="context"/> (null: none).</summary>
    private static async Task<Rig> ActiveCall(SynchronizationContext? context = null)
    {
        var bridge = new FakeBridge();
        var core = new FakeCore { Key = 101 };
        var accounts = new Accounts(bridge, (_, _) => core, MediaOptions.Custom);
        Phone phone = await Task.Run(() =>
        {
            SynchronizationContext? before = SynchronizationContext.Current;
            SynchronizationContext.SetSynchronizationContext(context);
            try { return accounts.Add(Alice); }
            finally { SynchronizationContext.SetSynchronizationContext(before); }
        });
        core.SendCall(CoreChange.Created, FakeCore.Outgoing(1));
        core.SendCall(CoreChange.Answered, Live);
        await Eventually(() => phone.ActiveCall is { State: CallState.Active }, "the active call");
        phone.PostMode(LegMode.Private);
        await Eventually(() => phone.ActiveCall!.Mode == LegMode.Private, "the private mode");
        await Task.Delay(50); // the notice of the mode comes right after it
        return new Rig(accounts, bridge, core, phone, phone.ActiveCall!);
    }

    private static async Task<List<AccountEvent>> Rest(Accounts accounts)
    {
        using var limit = new CancellationTokenSource(Patience);
        var events = new List<AccountEvent>();
        await foreach (AccountEvent e in accounts.Events.WithCancellation(limit.Token)) events.Add(e);
        return events;
    }

    private static IEnumerable<LegMode> Modes(IEnumerable<AccountEvent> events) =>
        events.Where(e => e.Kind == AccountEventKind.Mode).Select(e => e.Mode!.Value);

    // ---- Handlers that throw ----------------------------------------------------------------------

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task Handlers_that_throw_hide_no_notice_from_anyone_and_what_they_threw_surfaces_after_the_rest_was_told(bool withContext)
    {
        var log = new ConcurrentQueue<string>();
        void Surfaced(Exception e)
        {
            foreach (Exception one in e is AggregateException many ? many.InnerExceptions.ToArray() : new[] { e }) log.Enqueue("surfaced " + one.Message);
        }
        using var context = new UiContext(Surfaced);
        Rig rig = await ActiveCall(withContext ? context : null);
        rig.Phone.Unhandled = Surfaced;
        foreach (string who in new[] { "first", "second" })
        {
            rig.Call.PropertyChanged += (_, e) =>
            {
                log.Enqueue($"{who} {e.PropertyName}");
                if (e.PropertyName == nameof(Call.End)) throw new InvalidOperationException(who);
            };
        }

        rig.Core.SendCall(CoreChange.Ended, Over);
        await Eventually(() => log.Count(line => line.StartsWith("surfaced")) == 2 && log.Contains("second State"), "every notice and both exceptions; seen: " + string.Join(", ", log));

        Assert.Equal(
            new[] { "first End", "second End", "first Mode", "second Mode", "first State", "second State", "surfaced first", "surfaced second" }, log);
        await rig.Accounts.StopAsync().WaitAsync(Patience);
    }

    // ---- A context whose Post throws --------------------------------------------------------------

    /// <summary>Keeps what is traced while it lives.</summary>
    private sealed class Traced : System.Diagnostics.TraceListener
    {
        public readonly ConcurrentQueue<string> Lines = new();
        public Traced() => System.Diagnostics.Trace.Listeners.Add(this);
        public override void Write(string? message) { }
        public override void WriteLine(string? message) => Lines.Enqueue(message ?? "");

        protected override void Dispose(bool disposing)
        {
            System.Diagnostics.Trace.Listeners.Remove(this);
            base.Dispose(disposing);
        }
    }

    /// <summary>A listener that throws on the line of a lost notice (and on no other test's).</summary>
    private sealed class BrokenListener(string line) : System.Diagnostics.TraceListener
    {
        public override void Write(string? message) { }

        public override void WriteLine(string? message)
        {
            if (message?.Contains(line) == true) throw new InvalidOperationException("the listener is broken");
        }
    }

    /// <summary>A phone whose context refused the notice of a mode.</summary>
    private static async Task<(Rig Rig, DyingContext Context)> LostNotice()
    {
        var context = new DyingContext();
        Rig rig = await ActiveCall(context);
        rig.Call.PropertyChanged += (_, _) => { };
        context.Gone = true;
        rig.Phone.PostMode(LegMode.Held);
        await Eventually(() => rig.Call.Mode == LegMode.Held, "the mode whose notice is lost");
        await Task.Delay(50); // its notice, which cannot be posted
        return (rig, context);
    }

    [Theory]
    [InlineData("mode")]
    [InlineData("held")]
    [InlineData("end")]
    public async Task A_Post_that_throws_does_not_end_the_phones_loop_is_traced_at_once_and_no_stop_throws_for_it(string during)
    {
        using var traced = new Traced();
        var context = new DyingContext { Reason = $"gone during {during}" };
        Rig rig = await ActiveCall(context);
        rig.Call.PropertyChanged += (_, _) => { };
        context.Gone = true;
        if (during == "mode") rig.Phone.PostMode(LegMode.Held);
        if (during == "held") rig.Core.SendCall(CoreChange.Held, Live with { Held = true });
        if (during == "end") rig.Core.SendCall(CoreChange.Ended, Over);
        await Eventually(() => traced.Lines.Any(line => line.Contains(context.Reason)), "the trace of the lost notice");
        string name = during switch { "mode" => nameof(Call.Mode), "held" => nameof(Call.IsOnHold), _ => nameof(Call.State) };
        Assert.Contains(traced.Lines, line => line.Contains(context.Reason) && line.Contains(name));
        context.Gone = false;

        if (during != "end") rig.Core.SendCall(CoreChange.Ended, Over);
        await rig.Call.WaitEndedAsync().WaitAsync(TimeSpan.FromSeconds(3));

        await rig.Accounts.StopAsync().WaitAsync(Patience);
        await rig.Accounts.StopAsync().WaitAsync(Patience);
        await rig.Phone.StopAsync().WaitAsync(Patience);
        Assert.Equal(1, rig.Bridge.Commands.Count(c => c == "stop"));
        List<AccountEvent> events = await Rest(rig.Accounts);
        Assert.Equal(AccountEventKind.Call, events.Last(e => e.Call == rig.Call).Kind); // the end is told, whatever could not be posted
        Assert.Equal(during == "mode" ? new[] { LegMode.Private, LegMode.Held, LegMode.Idle } : new[] { LegMode.Private, LegMode.Idle }, Modes(events));
    }

    [Fact]
    public async Task A_trace_listener_that_throws_on_a_lost_notice_does_not_end_the_phones_loop()
    {
        const string Reason = "gone with a broken listener";
        using var broken = new BrokenListener(Reason);
        var context = new DyingContext { Reason = Reason };
        Rig rig = await ActiveCall(context);
        rig.Call.PropertyChanged += (_, _) => { };
        System.Diagnostics.Trace.Listeners.Add(broken);
        try
        {
            context.Gone = true;
            rig.Core.SendCall(CoreChange.Held, Live with { Held = true });
            rig.Core.SendCall(CoreChange.Ended, Over);
            await rig.Call.WaitEndedAsync().WaitAsync(TimeSpan.FromSeconds(3));
            await rig.Accounts.StopAsync().WaitAsync(Patience);
        }
        finally
        {
            System.Diagnostics.Trace.Listeners.Remove(broken);
        }
    }

    /// <summary>A context that runs what is posted to it at once, on the thread that posts.</summary>
    private sealed class InlineContext : SynchronizationContext
    {
        public override void Post(SendOrPostCallback d, object? state) => d(state);
    }

    [Fact]
    public async Task On_a_context_that_runs_its_posts_at_once_what_a_handler_throws_is_traced_after_all_were_told_and_the_phone_goes_on()
    {
        const string Reason = "a handler of the inline context";
        using var traced = new Traced();
        Rig rig = await ActiveCall(new InlineContext());
        var told = new ConcurrentQueue<string>();
        rig.Call.PropertyChanged += (_, e) => { if (e.PropertyName == nameof(Call.End)) throw new InvalidOperationException(Reason); };
        rig.Call.PropertyChanged += (_, e) => told.Enqueue(e.PropertyName ?? "");

        rig.Core.SendCall(CoreChange.Ended, Over);
        await Eventually(() => traced.Lines.Any(line => line.Contains(Reason)), "the trace of what the handler threw");

        Assert.Equal(new[] { nameof(Call.End), nameof(Call.Mode), nameof(Call.State) }, told);
        Assert.Contains(traced.Lines, line => line.Contains(Reason) && line.Contains("or a handler threw"));
        await rig.Accounts.StopAsync().WaitAsync(Patience);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task Under_await_using_a_lost_notice_does_not_replace_the_apps_own_exception(bool usingAccounts)
    {
        (Rig rig, _) = await LostNotice();
        IAsyncDisposable used = usingAccounts ? rig.Accounts : rig.Phone;

        var seen = await Assert.ThrowsAsync<InvalidDataException>(async () =>
        {
            await using (used) throw new InvalidDataException("the app's own");
        });

        Assert.Equal("the app's own", seen.Message);
        await rig.Accounts.StopAsync().WaitAsync(Patience);
    }

    [Fact]
    public async Task A_lost_notice_does_not_hide_the_Bridges_refusal_and_the_next_stops_succeed()
    {
        (Rig rig, _) = await LostNotice();
        rig.Bridge.Refuse("stop", PhoneError.WrongState);

        var refusal = await Assert.ThrowsAsync<PhoneException>(() => rig.Accounts.StopAsync().WaitAsync(Patience));
        Assert.Equal(PhoneError.WrongState, refusal.Error);

        rig.Bridge.Accept("stop");
        await rig.Accounts.StopAsync().WaitAsync(Patience);
        await rig.Accounts.StopAsync().WaitAsync(Patience);
        Assert.Equal(2, rig.Bridge.Commands.Count(c => c == "stop"));
        Assert.Contains(LegMode.Held, Modes(await Rest(rig.Accounts)));
    }

    [Fact]
    public async Task A_removal_does_not_throw_for_a_lost_notice()
    {
        (Rig rig, _) = await LostNotice();
        await rig.Accounts.RemoveAsync(Alice).WaitAsync(Patience);
        await rig.Accounts.StopAsync().WaitAsync(Patience);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task A_lost_notice_does_not_hide_a_failure_of_the_Cores_stop_or_of_its_events(bool stopFails)
    {
        (Rig rig, _) = await LostNotice();
        if (stopFails) rig.Core.Refuse("stop", PhoneError.Busy);
        else rig.Core.Fault(new PhoneException(PhoneError.Busy, "the channel broke"));

        Assert.Equal(PhoneError.Busy, (await Assert.ThrowsAsync<PhoneException>(() => rig.Accounts.StopAsync().WaitAsync(Patience))).Error);
        Assert.Equal(PhoneError.Busy, (await Assert.ThrowsAsync<PhoneException>(() => rig.Phone.StopAsync().WaitAsync(Patience))).Error);
    }

    // ---- Handlers that wait -----------------------------------------------------------------------

    [Theory]
    [InlineData(nameof(Call.Mode))]
    [InlineData(nameof(Call.State))]
    public async Task A_handler_may_await_the_end_of_the_call_the_removal_and_the_stop(string notice)
    {
        Rig rig = await ActiveCall();
        var done = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        int entered = 0;
        rig.Call.PropertyChanged += async (_, e) =>
        {
            if (e.PropertyName != notice || Interlocked.Exchange(ref entered, 1) != 0) return;
            try
            {
                await rig.Call.WaitEndedAsync();
                await rig.Accounts.RemoveAsync(Alice);
                await rig.Accounts.StopAsync();
                done.SetResult();
            }
            catch (Exception why)
            {
                done.SetException(why);
            }
        };

        if (notice == nameof(Call.Mode)) rig.Phone.PostMode(LegMode.Held);
        rig.Core.SendCall(CoreChange.Ended, Over);

        await done.Task.WaitAsync(Patience);
    }

    // ---- Nothing after a stop ----------------------------------------------------------------------

    private static void SendChanges(Rig rig, int count)
    {
        for (int n = 0; n < count; n++) rig.Core.SendCall(CoreChange.Held, Live with { Held = n % 2 == 0 });
        rig.Core.SendCall(CoreChange.Ended, Over);
    }

    [Theory]
    [InlineData("Phone.StopAsync")]
    [InlineData("Phone.DisposeAsync")]
    [InlineData("Accounts.StopAsync")]
    [InlineData("Accounts.DisposeAsync")]
    [InlineData("Accounts.RemoveAsync")]
    public async Task With_no_context_no_handler_runs_after_a_stop_that_succeeded_has_returned(string how)
    {
        Rig rig = await ActiveCall();
        int told = 0, late = 0;
        bool returned = false;
        void Slow()
        {
            Thread.Sleep(10); // the notices pile up behind it
            Interlocked.Increment(ref told);
            if (Volatile.Read(ref returned)) Interlocked.Increment(ref late);
        }
        rig.Call.PropertyChanged += (_, _) => Slow();
        rig.Phone.PropertyChanged += (_, _) => Slow();
        SendChanges(rig, 20);

        await (how switch
        {
            "Phone.StopAsync" => rig.Phone.StopAsync(),
            "Phone.DisposeAsync" => rig.Phone.DisposeAsync().AsTask(),
            "Accounts.StopAsync" => rig.Accounts.StopAsync(),
            "Accounts.DisposeAsync" => rig.Accounts.DisposeAsync().AsTask(),
            _ => rig.Accounts.RemoveAsync(Alice),
        }).WaitAsync(Patience);
        Volatile.Write(ref returned, true);
        int toldByThen = Volatile.Read(ref told);
        await Task.Delay(300);

        Assert.Equal((toldByThen, 0), (Volatile.Read(ref told), Volatile.Read(ref late)));
        Assert.True(toldByThen >= 25, $"only {toldByThen} notices: 20 of the hold, the end, the mode, the state, the active call and the registration were due");
        await rig.Accounts.StopAsync().WaitAsync(Patience);
    }

    [Fact]
    public async Task On_a_context_that_runs_its_posts_in_order_what_follows_an_awaited_stop_there_runs_after_every_notice()
    {
        using var context = new UiContext(_ => { });
        Rig rig = await ActiveCall(context);
        int told = 0, late = 0;
        bool returned = false;
        rig.Call.PropertyChanged += (_, _) =>
        {
            Thread.Sleep(10);
            Interlocked.Increment(ref told);
            if (Volatile.Read(ref returned)) Interlocked.Increment(ref late);
        };
        SendChanges(rig, 20);

        var done = new TaskCompletionSource<int>(TaskCreationOptions.RunContinuationsAsynchronously);
        context.Post(async _ =>
        {
            SynchronizationContext.SetSynchronizationContext(context);
            await rig.Phone.StopAsync();
            Volatile.Write(ref returned, true);
            done.SetResult(Volatile.Read(ref told));
        }, null);

        Assert.Equal(23, await done.Task.WaitAsync(Patience)); // 20 of the hold, the end, the mode and the state
        await Task.Delay(200);
        Assert.Equal((23, 0), (Volatile.Read(ref told), Volatile.Read(ref late)));
        await rig.Accounts.StopAsync().WaitAsync(Patience);
    }

    // ---- A stop that fails ------------------------------------------------------------------------

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task When_a_phones_stop_fails_all_that_came_before_is_still_told_then_the_events_end(bool handlerWaitsForTheStop)
    {
        Rig rig = await ActiveCall();
        rig.Core.Refuse("stop", PhoneError.Unknown);
        var telling = new ManualResetEventSlim(); // neither is disposed: when the test fails, a handler may still use them
        var release = new ManualResetEventSlim();
        bool stopReturned = false;
        int entered = 0;
        rig.Call.PropertyChanged += (_, _) =>
        {
            if (Interlocked.Exchange(ref entered, 1) != 0) return;
            telling.Set();
            release.Wait(Patience);
            if (!handlerWaitsForTheStop) return;
            try { stopReturned = rig.Accounts.StopAsync().Wait(TimeSpan.FromSeconds(5)); }
            catch (AggregateException) { stopReturned = true; }
        };
        rig.Phone.PostMode(LegMode.Held);
        Assert.True(telling.Wait(Patience));
        rig.Phone.PostMode(LegMode.Merged);
        rig.Core.SendCall(CoreChange.Ended, Over); // behind the notice that is held up, and before the stop

        if (handlerWaitsForTheStop) release.Set();
        var failure = await Assert.ThrowsAsync<PhoneException>(() => rig.Accounts.StopAsync().WaitAsync(Patience));
        Assert.Equal(PhoneError.Unknown, failure.Error);
        Assert.Contains("stop", rig.Bridge.Commands);
        release.Set();

        List<AccountEvent> events = await Rest(rig.Accounts);
        Assert.Equal(new[] { LegMode.Private, LegMode.Held, LegMode.Merged, LegMode.Idle }, Modes(events));
        Assert.Equal(AccountEventKind.Call, events.Last(e => e.Call == rig.Call).Kind);
        Assert.Equal(CallState.Ended, rig.Call.State);
        Assert.Equal(handlerWaitsForTheStop, stopReturned);
    }

    [Fact]
    public async Task The_events_wait_also_for_the_loop_of_a_phone_whose_removal_failed()
    {
        Rig rig = await ActiveCall();
        rig.Core.Refuse("stop", PhoneError.Unknown);
        var telling = new ManualResetEventSlim(); // neither is disposed: when the test fails, a handler may still use them
        var release = new ManualResetEventSlim();
        rig.Call.PropertyChanged += (_, _) =>
        {
            telling.Set();
            release.Wait(Patience);
        };
        rig.Phone.PostMode(LegMode.Held);
        Assert.True(telling.Wait(Patience));
        rig.Phone.PostMode(LegMode.Merged);

        await Assert.ThrowsAsync<PhoneException>(() => rig.Accounts.RemoveAsync(Alice).WaitAsync(Patience));
        await rig.Accounts.StopAsync().WaitAsync(Patience); // the removal has reported its failure
        release.Set();

        Assert.Equal(new[] { LegMode.Private, LegMode.Held, LegMode.Merged }, Modes(await Rest(rig.Accounts)));
    }

    [Fact]
    public async Task When_the_Cores_stop_fails_all_that_it_had_told_is_applied_and_nothing_that_comes_later()
    {
        var core = new FakeCore();
        core.Refuse("stop", PhoneError.Busy);
        Phone phone = await Task.Run(() => new Phone(core, MediaOptions.Custom));
        var telling = new ManualResetEventSlim(); // neither is disposed: when the test fails, the handler may still use them
        var release = new ManualResetEventSlim();
        phone.PropertyChanged += (_, e) =>
        {
            if (e.PropertyName != nameof(Phone.Registration)) return;
            telling.Set();
            release.Wait(Patience);
        };
        core.SendRegistration(FakeCore.Registered);
        Assert.True(telling.Wait(Patience)); // the loop is held up: it has taken nothing of what follows
        core.SendCall(CoreChange.Created, FakeCore.Outgoing(1));
        core.SendCall(CoreChange.Answered, Live);
        phone.PostMode(LegMode.Private);

        await Assert.ThrowsAsync<PhoneException>(() => phone.StopAsync().WaitAsync(Patience));
        core.SendCall(CoreChange.Ended, Over);
        phone.PostMode(LegMode.Held);
        release.Set();
        await phone.Loop.WaitAsync(Patience);

        Call call = Assert.Single(phone.Calls);
        Assert.Equal((CallState.Active, LegMode.Private), (call.State, call.Mode));
    }

    [Theory]
    [InlineData("the Core's stop fails")]
    [InlineData("the Core's events fail")]
    [InlineData("the Core stops without the end")]
    public async Task When_the_phone_is_over_and_no_end_was_told_the_waits_for_its_calls_fail_and_do_not_hang(string how)
    {
        var core = new FakeCore();
        Phone phone = await Task.Run(() => new Phone(core, MediaOptions.Custom));
        Call answered = phone.StartCall("2003");
        core.SendCall(CoreChange.Created, FakeCore.Outgoing(answered.Id));
        core.SendCall(CoreChange.Answered, FakeCore.Answered(FakeCore.Outgoing(answered.Id)));
        await answered.WaitConnectedAsync().WaitAsync(Patience);
        Call unlisted = phone.StartCall("2004"); // the Core never tells of it
        Task<Call> dial = phone.DialAsync("2005");
        Task[] waits =
        {
            answered.WaitEndedAsync(), unlisted.WaitConnectedAsync(), unlisted.WaitEndedAsync(), unlisted.WaitEndedAsync(new CancellationTokenSource().Token), dial,
        };

        switch (how)
        {
            case "the Core's stop fails":
                core.Refuse("stop", PhoneError.Busy);
                for (int i = 0; i < 2; i++) // the failure is final: a later stop gives it again and does not ask the Core
                {
                    Assert.Equal(PhoneError.Busy, (await Assert.ThrowsAsync<PhoneException>(() => phone.StopAsync().WaitAsync(Patience))).Error);
                }
                Assert.Equal(1, core.Commands.Count(c => c == "stop"));
                break;
            case "the Core's events fail":
                core.Fault(new InvalidOperationException("the channel broke"));
                break;
            default:
                core.SendStoppedEvent();
                break;
        }

        foreach (Task wait in waits)
        {
            Assert.Equal(PhoneError.Stopped, (await Assert.ThrowsAsync<PhoneException>(() => wait.WaitAsync(TimeSpan.FromSeconds(2)))).Error);
        }
        await answered.WaitConnectedAsync().WaitAsync(Patience); // it was answered: that stays so
        Assert.Equal(CallState.Active, answered.State); // no end is made up
        Assert.Null(answered.End);
        Call late = phone.StartCall("2006"); // a dial whose id comes when the loop is over already
        await Assert.ThrowsAsync<PhoneException>(() => late.WaitConnectedAsync().WaitAsync(TimeSpan.FromSeconds(2)));
        await Assert.ThrowsAsync<PhoneException>(() => late.WaitEndedAsync().WaitAsync(TimeSpan.FromSeconds(2)));
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task An_end_queued_behind_a_notice_that_is_held_up_reaches_the_waits_though_the_stop_came_meanwhile(bool stopFails)
    {
        var core = new FakeCore();
        if (stopFails) core.Refuse("stop", PhoneError.Busy);
        Phone phone = await Task.Run(() => new Phone(core, MediaOptions.Custom));
        var telling = new ManualResetEventSlim(); // neither is disposed: when the test fails, a handler may still use them
        var release = new ManualResetEventSlim();
        phone.PropertyChanged += (_, e) =>
        {
            if (e.PropertyName != nameof(Phone.Registration) || telling.IsSet) return;
            telling.Set();
            release.Wait(Patience);
        };
        Call call = phone.StartCall("2003");
        Task connected = call.WaitConnectedAsync();
        Task<CallEnd> ended = call.WaitEndedAsync();
        core.SendRegistration(FakeCore.Registered);
        Assert.True(telling.Wait(Patience));
        core.SendCall(CoreChange.Created, FakeCore.Outgoing(call.Id));
        core.SendCall(CoreChange.Ended, FakeCore.Ended(FakeCore.Outgoing(call.Id), CallEndKind.Busy, 486));

        Task stopping = phone.StopAsync();
        if (stopFails) await Assert.ThrowsAsync<PhoneException>(() => stopping.WaitAsync(Patience));
        else await Task.Delay(300); // the time the stop needs to fail the waits, if it does not wait for the loop
        Assert.False(connected.IsCompleted || ended.IsCompleted, "a wait was over before the queued end was applied");
        release.Set();

        Assert.Equal(CallEndKind.Busy, (await ended.WaitAsync(Patience)).Kind);
        Assert.Equal(CallEndKind.Busy, (await Assert.ThrowsAsync<CallFailedException>(() => connected.WaitAsync(Patience))).End.Kind);
        if (!stopFails) await stopping.WaitAsync(Patience);
    }

    /// <summary>
    /// A call whose waits have failed and that nobody awaited or holds: the exception both its tasks have (read from the wait for the
    /// answer, so that the one for the end is not observed here), and the task of the end. Not inlined, so that no frame keeps the call.
    /// </summary>
    [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
    private static (Exception Over, WeakReference Ended) Forgotten()
    {
        var phone = new Phone(new FakeCore(), MediaOptions.Custom);
        Call call = phone.StartCall("2003");
        phone.StopAsync().GetAwaiter().GetResult();
        return (call.WaitConnectedAsync().Exception!.InnerException!, new WeakReference(call.WaitEndedAsync()));
    }

    [Fact]
    public async Task A_failed_wait_for_the_end_that_nobody_awaits_is_not_an_unobserved_exception()
    {
        var unobserved = new ConcurrentQueue<Exception>(); // of the whole process: this call's exception is told apart by its identity
        void Seen(object? sender, UnobservedTaskExceptionEventArgs e)
        {
            foreach (Exception one in e.Exception.InnerExceptions) unobserved.Enqueue(one);
        }
        TaskScheduler.UnobservedTaskException += Seen;
        try
        {
            (Exception over, WeakReference ended) = await Task.Run(Forgotten);
            Assert.Equal(PhoneError.Stopped, Assert.IsType<PhoneException>(over).Error);
            await Eventually(() =>
            {
                GC.Collect();
                GC.WaitForPendingFinalizers();
                return !ended.IsAlive;
            }, "the task of the end is collected"); // or nothing could have been reported
            GC.Collect();
            GC.WaitForPendingFinalizers();
            Assert.DoesNotContain(unobserved, e => ReferenceEquals(e, over));
        }
        finally
        {
            TaskScheduler.UnobservedTaskException -= Seen;
        }
    }

    // ---- The Core's events fail -------------------------------------------------------------------

    [Fact]
    public async Task A_fault_of_the_Cores_events_reaches_StopAsync_after_the_events_before_it_were_applied()
    {
        Rig rig = await ActiveCall();
        rig.Core.SendCall(CoreChange.Ended, Over);
        rig.Core.Fault(new InvalidOperationException("the channel broke"));

        var failure = await Assert.ThrowsAsync<InvalidOperationException>(() => rig.Phone.StopAsync().WaitAsync(Patience));

        Assert.Equal("the channel broke", failure.Message);
        Assert.Equal(CallState.Ended, rig.Call.State);
        await Assert.ThrowsAsync<InvalidOperationException>(() => rig.Accounts.StopAsync().WaitAsync(Patience));
        Assert.Contains("stop", rig.Bridge.Commands);
        Assert.Equal(AccountEventKind.Call, (await Rest(rig.Accounts)).Last(e => e.Call == rig.Call).Kind);
    }

    // ---- Modes behind the stop --------------------------------------------------------------------

    [Fact]
    public async Task Modes_that_come_behind_Stopped_are_not_told_as_they_have_no_call_to_name()
    {
        var core = new FakeCore();
        var told = new ConcurrentQueue<(LegMode? Mode, Call? Call)>();
        Phone phone = await Task.Run(() => new Phone(core, MediaOptions.Custom, Alice, (kind, call, _, mode) =>
        {
            if (kind == AccountEventKind.Mode) told.Enqueue((mode, call));
        }));
        var telling = new ManualResetEventSlim(); // neither is disposed: when the test fails, a handler may still use them
        var release = new ManualResetEventSlim();
        phone.PropertyChanged += (_, e) =>
        {
            if (e.PropertyName != nameof(Phone.Registration)) return;
            telling.Set();
            release.Wait(Patience);
        };

        core.SendStoppedEvent();
        Assert.True(telling.Wait(Patience)); // the loop is inside the Stopped event: what is queued now is behind it
        phone.PostMode(LegMode.Private);
        phone.PostMode(LegMode.Idle);
        release.Set();
        await phone.StopAsync().WaitAsync(Patience);
        phone.PostMode(LegMode.Held);

        Assert.Empty(told);
    }
}
