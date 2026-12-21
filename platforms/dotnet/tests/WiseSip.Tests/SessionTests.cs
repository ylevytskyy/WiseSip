using WiseSip.Internal;
using Xunit;

namespace WiseSip.Tests;

public sealed class SessionTests
{
    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(10);

    /// <summary>Waits until the condition holds (the phone applies events on its own thread).</summary>
    private static async Task Eventually(Func<bool> condition, string what)
    {
        var clock = System.Diagnostics.Stopwatch.StartNew();
        while (!condition())
        {
            if (clock.Elapsed > Patience) throw new Xunit.Sdk.XunitException($"timed out after {Patience.TotalSeconds:0} s waiting for: {what}");
            await Task.Delay(5);
        }
    }

    /// <summary>The names a PropertyChanged event carried, in order.</summary>
    private sealed class Changes
    {
        private readonly List<string> _names = new();
        public Changes(System.ComponentModel.INotifyPropertyChanged source) =>
            source.PropertyChanged += (_, e) => { lock (_names) _names.Add(e.PropertyName ?? ""); };
        public IReadOnlyList<string> Names { get { lock (_names) return _names.ToArray(); } }
    }

    [Fact]
    public async Task IncomingCalls_ends_when_the_Core_says_it_has_stopped_without_StopAsync()
    {
        var fake = new FakeCore();
        await using var phone = new Phone(fake, MediaOptions.Custom);
        Task reader = Task.Run(async () => { await foreach (Call _ in phone.IncomingCalls) { } });

        fake.SendRegistration(new Registration(RegistrationState.Lost));
        fake.SendStoppedEvent();

        Task done = await Task.WhenAny(reader, Task.Delay(Patience));
        Assert.True(ReferenceEquals(reader, done), "IncomingCalls did not end within the bound after Lost and Stopped");
        await reader;
        Assert.DoesNotContain("stop", fake.Commands);
        await using IAsyncEnumerator<Call> later = phone.IncomingCalls.GetAsyncEnumerator();
        Assert.False(await later.MoveNextAsync().AsTask().WaitAsync(Patience));
        await phone.StopAsync().WaitAsync(Patience); // still correct after
    }

    [Fact]
    public async Task The_events_of_an_incoming_call_are_what_Calls_State_and_the_flags_say()
    {
        var fake = new FakeCore();
        await using var phone = new Phone(fake, MediaOptions.Custom);
        var phoneChanges = new Changes(phone);
        await using IAsyncEnumerator<Call> incoming = phone.IncomingCalls.GetAsyncEnumerator();

        fake.SendRegistration(FakeCore.Registered);
        await Eventually(() => phone.Registration.State == RegistrationState.Registered, "registered");

        CallSnapshot ringing = FakeCore.Incoming(1, "sip:2001@127.0.0.1");
        fake.SendCall(CoreChange.Created, ringing);
        await Eventually(() => phone.IncomingCall is not null, "the incoming call");
        Call call = phone.IncomingCall!;
        var callChanges = new Changes(call);
        Assert.Equal(new[] { call }, phone.Calls);
        Assert.Null(phone.ActiveCall);
        Assert.Equal(1UL, call.Id);
        Assert.Equal(CallDirection.Incoming, call.Direction);
        Assert.Equal("sip:2001@127.0.0.1", call.Remote);
        Assert.Equal("call-id-1", call.SipCallId);
        Assert.Equal(CallState.Incoming, call.State);
        Assert.True(call.HasVideo);
        Assert.False(call.IsOnHold);
        Assert.False(call.IsRemoteOnHold);
        Assert.Null(call.End);

        // Answered, audio only.
        CallSnapshot answered = FakeCore.Answered(ringing, video: false);
        fake.SendCall(CoreChange.Answered, answered);
        await Eventually(() => call.State == CallState.Active, "active");
        Assert.Same(call, phone.ActiveCall);
        Assert.Null(phone.IncomingCall);
        Assert.False(call.HasVideo);
        Assert.False(call.IsRemoteOnHold);

        fake.SendCall(CoreChange.RemoteHeld, answered with { RemoteHeld = true });
        await Eventually(() => call.IsRemoteOnHold, "remote hold");
        Assert.Equal(CallState.Active, call.State);
        Assert.False(call.IsOnHold);
        Assert.Same(call, phone.ActiveCall);

        fake.SendCall(CoreChange.RemoteResumed, answered);
        await Eventually(() => !call.IsRemoteOnHold, "remote resume");
        Assert.Equal(CallState.Active, call.State);

        fake.SendCall(CoreChange.Ended, FakeCore.Ended(answered, CallEndKind.RemoteHangup));
        await Eventually(() => call.State == CallState.Ended, "ended");
        Assert.Equal(CallEndKind.RemoteHangup, call.End?.Kind);
        Assert.Null(phone.ActiveCall);
        Assert.Null(phone.IncomingCall);
        Assert.Equal(new[] { call }, phone.Calls); // an ended call stays in the list

        // The incoming-call stream gave the call once, and ends with the phone.
        Assert.True(await incoming.MoveNextAsync().AsTask().WaitAsync(Patience));
        Assert.Same(call, incoming.Current);
        await phone.StopAsync();
        Assert.False(await incoming.MoveNextAsync().AsTask().WaitAsync(Patience));

        Assert.Contains("State", callChanges.Names);
        Assert.Contains("IsRemoteOnHold", callChanges.Names);
        Assert.Contains("HasVideo", callChanges.Names);
        Assert.Contains("End", callChanges.Names);
        Assert.Contains("Calls", phoneChanges.Names);
        Assert.Contains("IncomingCall", phoneChanges.Names);
        Assert.Contains("ActiveCall", phoneChanges.Names);
        Assert.Contains("Registration", phoneChanges.Names);
    }

    [Fact]
    public async Task The_model_is_already_published_when_a_call_state_or_the_incoming_stream_is_seen()
    {
        // Many phones at once, with a reader that spins on Call.State and on the incoming stream, so it runs while the loop is still applying the event.
        await Task.WhenAll(Enumerable.Range(0, 400).Select(async _ =>
        {
            var fake = new FakeCore();
            await using var phone = new Phone(fake, MediaOptions.Custom);
            await using IAsyncEnumerator<Call> incoming = phone.IncomingCalls.GetAsyncEnumerator();
            fake.SendRegistration(FakeCore.Registered);
            CallSnapshot ringing = FakeCore.Incoming(1, "sip:2001@127.0.0.1");
            fake.SendCall(CoreChange.Created, ringing);
            Assert.True(await incoming.MoveNextAsync().AsTask().WaitAsync(Patience));
            Call call = incoming.Current;
            Assert.Same(call, phone.IncomingCall);
            Assert.Equal(new[] { call }, phone.Calls);

            CallSnapshot answered = FakeCore.Answered(ringing, video: false);
            fake.SendCall(CoreChange.Answered, answered);
            await SpinUntil(() => call.State == CallState.Active);
            Assert.Same(call, phone.ActiveCall);
            Assert.Null(phone.IncomingCall);

            fake.SendCall(CoreChange.Ended, FakeCore.Ended(answered, CallEndKind.RemoteHangup));
            await SpinUntil(() => call.State == CallState.Ended);
            Assert.Null(phone.ActiveCall);
            Assert.Null(phone.IncomingCall);
        }));
    }

    private static async Task SpinUntil(Func<bool> condition)
    {
        var clock = System.Diagnostics.Stopwatch.StartNew();
        while (!condition())
        {
            if (clock.Elapsed > Patience) throw new Xunit.Sdk.XunitException("timed out waiting for the call state");
            await Task.Yield();
        }
    }

    // ---- What wakes or is told comes after what it tells of ----------------------------------------

    private const int Rounds = 10;

    /// <summary>On a thread of its own: spins until something is seen and reads at once, so it reads while the loop is still applying the event.</summary>
    private static Task<T> OnceSeen<T>(Func<bool> seen, Func<T> read)
    {
        using var spinning = new ManualResetEventSlim();
        Task<T> reader = Task.Factory.StartNew(() =>
        {
            var clock = System.Diagnostics.Stopwatch.StartNew();
            spinning.Set();
            while (!seen())
            {
                if (clock.Elapsed > Patience) throw new Xunit.Sdk.XunitException("timed out spinning");
            }
            return read();
        }, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);
        spinning.Wait();
        return reader;
    }

    /// <summary>Thousands of waits on one task: completing it takes a while after it already reads as completed, so what is done after it is late.</summary>
    private static Task[] Crowd(Func<CancellationToken, Task> wait, CancellationToken ct) =>
        Enumerable.Range(0, 5000).Select(_ => wait(ct)).ToArray();

    [Fact]
    public async Task The_registration_is_already_published_when_the_wait_of_RegisterAsync_completes()
    {
        for (int round = 0; round < Rounds; round++)
        {
            var fake = new FakeCore();
            await using var phone = new Phone(fake, MediaOptions.Custom);
            using var cts = new CancellationTokenSource();
            Task[] crowd = Crowd(ct => phone.Settled.WaitAsync(ct), cts.Token);
            Task<RegistrationState> seen = OnceSeen(() => phone.Settled.IsCompleted, () => phone.Registration.State);

            fake.SendRegistration(FakeCore.Registered);

            Assert.Equal(RegistrationState.Registered, await seen);
            await Task.WhenAll(crowd).WaitAsync(Patience);
        }
    }

    [Fact]
    public async Task ActiveCall_and_the_state_are_already_published_when_a_new_mode_is_seen()
    {
        const int Over = 1000; // ended calls behind the one that changes: giving every call its mode takes a while
        for (int round = 0; round < Rounds; round++)
        {
            var fake = new FakeCore();
            await using var phone = new Phone(fake, MediaOptions.Custom);
            CallSnapshot ringing = FakeCore.Incoming(1);
            fake.SendCall(CoreChange.Created, ringing);
            for (ulong id = 2; id < 2 + Over; id++) fake.SendCall(CoreChange.Created, FakeCore.Ended(FakeCore.Incoming(id), CallEndKind.Missed));
            await Eventually(() => phone.Calls.Count == 1 + Over, "every call is listed");
            Call call = phone.Calls[0];
            phone.PostMode(LegMode.Private); // kept for the call that becomes active

            Task<(Call?, CallState)> started = OnceSeen(() => call.Mode == LegMode.Private, () => (phone.ActiveCall, call.State));
            CallSnapshot answered = FakeCore.Answered(ringing);
            fake.SendCall(CoreChange.Answered, answered);
            Assert.Equal((call, CallState.Active), await started);

            Task<(Call?, CallState)> over = OnceSeen(() => call.Mode == LegMode.Idle, () => (phone.ActiveCall, call.State));
            fake.SendCall(CoreChange.Ended, FakeCore.Ended(answered, CallEndKind.RemoteHangup));
            Assert.Equal((null, CallState.Ended), await over);
        }
    }

    [Fact]
    public async Task The_call_that_had_the_mode_is_already_idle_when_the_one_that_takes_it_shows_it()
    {
        for (int round = 0; round < Rounds; round++)
        {
            var fake = new FakeCore();
            await using var phone = new Phone(fake, MediaOptions.Custom);
            fake.SendCall(CoreChange.Created, FakeCore.Outgoing(1));
            fake.SendCall(CoreChange.Answered, FakeCore.Answered(FakeCore.Outgoing(1)));
            fake.SendCall(CoreChange.Created, FakeCore.Incoming(2));
            await Eventually(() => phone.Calls.Count == 2, "both calls");
            Call had = phone.Calls[0], takes = phone.Calls[1];
            phone.PostMode(LegMode.Private);
            await Eventually(() => had.Mode == LegMode.Private, "the first call's mode");
            using var cts = new CancellationTokenSource();
            Task[] crowd = Crowd(takes.WaitConnectedAsync, cts.Token); // the settling of the call that takes the mode takes a while
            Task<LegMode> seen = OnceSeen(() => takes.Mode == LegMode.Private, () => had.Mode);

            fake.SendCall(CoreChange.Answered, FakeCore.Answered(FakeCore.Incoming(2)));

            Assert.Equal(LegMode.Idle, await seen);
            await Task.WhenAll(crowd).WaitAsync(Patience);
        }
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task The_calls_media_is_already_closed_when_the_wait_for_its_end_or_for_its_failed_answer_completes(bool waitEnded)
    {
        for (int round = 0; round < Rounds; round++)
        {
            var fake = new FakeCore();
            await using var phone = new Phone(fake, MediaOptions.Custom);
            Call call = phone.StartCall("2003");
            CallSnapshot dialled = FakeCore.Outgoing(call.Id);
            fake.SendCall(CoreChange.Created, dialled);
            Func<CancellationToken, Task> wait = waitEnded ? call.WaitEndedAsync : call.WaitConnectedAsync;
            using var cts = new CancellationTokenSource();
            Task[] crowd = Crowd(wait, cts.Token);
            Task plain = wait(CancellationToken.None);
            Task<bool> posted = OnceSeen(() => plain.IsCompleted, () =>
            {
                phone.MediaFor(call.Id).PostAudio(new AudioFrame(new short[] { 1 }, 48000)); // a closed stream takes nothing
                return true;
            });

            fake.SendCall(CoreChange.Ended, FakeCore.Ended(dialled, CallEndKind.Declined, 603));

            Assert.True(await posted);
            int frames = 0;
            await foreach (AudioFrame _ in call.AudioFrames) frames++;
            Assert.Equal(0, frames);
            await Task.WhenAll(crowd.Select(t => t.ContinueWith(static done => _ = done.Exception, TaskScheduler.Default))).WaitAsync(Patience);
        }
    }

    [Fact]
    public async Task ActiveCall_is_already_null_when_WaitEndedAsync_returns()
    {
        // Many phones at once, so the pool is busy and the continuation of WaitEndedAsync runs while the loop is still applying the event.
        await Task.WhenAll(Enumerable.Range(0, 400).Select(async _ =>
        {
            var fake = new FakeCore();
            await using var phone = new Phone(fake, MediaOptions.Custom);
            fake.SendRegistration(FakeCore.Registered);
            CallSnapshot first = FakeCore.Outgoing(1);
            fake.SendCall(CoreChange.Created, first);
            CallSnapshot answered = FakeCore.Answered(first);
            fake.SendCall(CoreChange.Answered, answered);
            Call call = phone.StartCall("2003");
            await call.WaitConnectedAsync().WaitAsync(Patience);
            fake.SendCall(CoreChange.Ended, FakeCore.Ended(answered, CallEndKind.RemoteHangup));
            await call.WaitEndedAsync().WaitAsync(Patience);
            Assert.Null(phone.ActiveCall);
            Assert.Null(phone.IncomingCall);
        }));
    }

    [Fact]
    public async Task An_outgoing_call_that_is_declined_fails_WaitConnected_and_one_that_is_answered_completes_it()
    {
        var fake = new FakeCore();
        await using var phone = new Phone(fake, MediaOptions.Custom);
        fake.SendRegistration(FakeCore.Registered);

        // Declined before an answer.
        Call declined = phone.StartCall("2003");
        CallSnapshot first = FakeCore.Outgoing(1);
        fake.SendCall(CoreChange.Created, first);
        Task connected = declined.WaitConnectedAsync();
        Task<CallEnd> ended = declined.WaitEndedAsync();
        await Eventually(() => phone.ActiveCall is not null, "the call in Calls");
        Assert.False(connected.IsCompleted);
        Assert.False(ended.IsCompleted);
        fake.SendCall(CoreChange.Ringing, first with { State = CallState.Ringing });
        await Eventually(() => declined.State == CallState.Ringing, "ringing");
        Assert.False(connected.IsCompleted);

        fake.SendCall(CoreChange.Ended, FakeCore.Ended(first with { State = CallState.Ringing }, CallEndKind.Declined, 603));
        var failure = await Assert.ThrowsAsync<CallFailedException>(() => connected.WaitAsync(Patience));
        Assert.Equal(CallEndKind.Declined, failure.End.Kind);
        Assert.Equal(603, failure.End.SipStatus);
        Assert.Equal(CallEndKind.Declined, (await ended.WaitAsync(Patience)).Kind);
        // After the call is over, both still answer the same.
        Assert.Equal(CallEndKind.Declined, (await declined.WaitEndedAsync().WaitAsync(Patience)).Kind);
        Assert.Equal(CallEndKind.Declined, (await Assert.ThrowsAsync<CallFailedException>(() => declined.WaitConnectedAsync().WaitAsync(Patience))).End.Kind);

        // Answered.
        Call answered = phone.StartCall("2003");
        CallSnapshot second = FakeCore.Outgoing(2);
        fake.SendCall(CoreChange.Created, second);
        Task connectedSecond = answered.WaitConnectedAsync();
        Task<CallEnd> endedSecond = answered.WaitEndedAsync();
        Assert.False(connectedSecond.IsCompleted);
        fake.SendCall(CoreChange.Answered, FakeCore.Answered(second));
        await connectedSecond.WaitAsync(Patience);
        Assert.False(endedSecond.IsCompleted);
        fake.SendCall(CoreChange.Ended, FakeCore.Ended(FakeCore.Answered(second), CallEndKind.LocalHangup));
        Assert.Equal(CallEndKind.LocalHangup, (await endedSecond.WaitAsync(Patience)).Kind);
        // A call that was answered stays connected after it ended, and says how it ended.
        await answered.WaitConnectedAsync().WaitAsync(Patience);
        Assert.Equal(CallEndKind.LocalHangup, (await answered.WaitEndedAsync().WaitAsync(Patience)).Kind);
    }

    [Fact]
    public async Task Cancelling_DialAsync_before_an_answer_hangs_the_call_up_and_ends_the_task_cancelled()
    {
        var fake = new FakeCore();
        await using var phone = new Phone(fake, MediaOptions.Custom);
        fake.SendRegistration(FakeCore.Registered);

        // A token that is cancelled already: nothing is dialled.
        using (var spent = new CancellationTokenSource())
        {
            spent.Cancel();
            Task<Call> never = phone.DialAsync("2003", true, spent.Token);
            await Assert.ThrowsAnyAsync<OperationCanceledException>(() => never.WaitAsync(Patience));
            Assert.True(never.IsCanceled);
            Assert.DoesNotContain(fake.Commands, c => c.StartsWith("dial", StringComparison.Ordinal));
        }

        using var cts = new CancellationTokenSource();
        Task<Call> dial = phone.DialAsync("2003", true, cts.Token);
        Assert.Contains("dial:2003:True", fake.Commands);
        CallSnapshot calling = FakeCore.Outgoing(1);
        fake.SendCall(CoreChange.Created, calling);
        fake.SendCall(CoreChange.Ringing, calling with { State = CallState.Ringing });
        await Eventually(() => phone.ActiveCall?.State == CallState.Ringing, "ringing");
        Assert.False(dial.IsCompleted);
        Assert.DoesNotContain("hang_up:1", fake.Commands);

        cts.Cancel();
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => dial.WaitAsync(Patience));
        Assert.True(dial.IsCanceled);
        Assert.Contains("hang_up:1", fake.Commands);
    }

    private static Account AccountOf(TestServer server, int index, string? password = null) =>
        new(server.Users[index].User, password ?? server.Users[index].Password, server.Host, server.Port);

    [Fact]
    public async Task Two_real_phones_register_and_one_dials_the_other_that_answers()
    {
        TestServer server = TestServer.FromEnvironment();
        using var limit = new CancellationTokenSource(Patience);
        await using Phone a = await Phone.RegisterAsync(AccountOf(server, 0), MediaOptions.Synthetic, limit.Token);
        await using Phone b = await Phone.RegisterAsync(AccountOf(server, 1), MediaOptions.Synthetic, limit.Token);
        Assert.Equal(RegistrationState.Registered, a.Registration.State);
        Assert.Equal(RegistrationState.Registered, b.Registration.State);

        await using IAsyncEnumerator<Call> ringing = b.IncomingCalls.GetAsyncEnumerator(limit.Token);
        Task<Call> answerer = Task.Run(async () =>
        {
            Assert.True(await ringing.MoveNextAsync());
            ringing.Current.Answer();
            return ringing.Current;
        });

        Call call = await a.DialAsync(server.Users[1].User, video: true, limit.Token);
        Assert.Equal(CallState.Active, call.State);
        Assert.Equal(CallDirection.Outgoing, call.Direction);
        Assert.Same(call, a.ActiveCall);
        Assert.Contains(call, a.Calls);
        Assert.NotEmpty(call.SipCallId);

        Call theirs = await answerer.WaitAsync(Patience);
        await theirs.WaitConnectedAsync(limit.Token);
        Assert.Equal(CallDirection.Incoming, theirs.Direction);
        Assert.Same(theirs, b.ActiveCall);

        CallStats? stats = await call.GetStatsAsync();
        Assert.NotNull(stats);

        call.HangUp();
        Assert.Equal(CallEndKind.LocalHangup, (await call.WaitEndedAsync(limit.Token)).Kind);
        Assert.Equal(CallEndKind.RemoteHangup, (await theirs.WaitEndedAsync(limit.Token)).Kind);
        Assert.Null(a.ActiveCall);
        Assert.Null(await call.GetStatsAsync()); // an ended call has no counters
    }

    [Fact]
    public async Task Commands_and_a_stop_of_the_same_real_phone_never_reach_a_freed_phone()
    {
        TestServer server = TestServer.FromEnvironment();
        using var limit = new CancellationTokenSource(Patience);
        Phone phone = await Phone.RegisterAsync(AccountOf(server, 0), MediaOptions.Synthetic, limit.Token);

        const int threads = 4;
        var started = new CountdownEvent(threads);
        var succeeded = new int[threads];
        var failures = new List<Exception>();
        var refusedAsStopped = new int[threads];
        Task[] workers = Enumerable.Range(0, threads).Select(index => Task.Run(() =>
        {
            started.Signal();
            bool on = false;
            // A command in flight when the stop begins must finish first; one that comes after is refused with Stopped.
            while (!limit.IsCancellationRequested)
            {
                try
                {
                    on = !on;
                    phone.IsMuted = on;
                    succeeded[index]++;
                }
                catch (PhoneException e) when (e.Error == PhoneError.Stopped)
                {
                    refusedAsStopped[index]++;
                    return;
                }
                catch (Exception e)
                {
                    lock (failures) failures.Add(e);
                    return;
                }
            }
        })).ToArray();

        Assert.True(started.Wait(Patience));
        await Eventually(() => succeeded.Sum() > 20, "commands accepted by the running phone");
        Task stop = phone.StopAsync();
        await stop.WaitAsync(Patience);
        await Task.WhenAll(workers).WaitAsync(Patience);

        lock (failures) Assert.Empty(failures); // an ObjectDisposedException here would be a command on a freed phone
        Assert.All(refusedAsStopped, count => Assert.Equal(1, count));
        Assert.Equal(RegistrationState.Stopped, phone.Registration.State);
        var after = Assert.Throws<PhoneException>(() => phone.StartCall("2003"));
        Assert.Equal(PhoneError.Stopped, after.Error);
        await phone.DisposeAsync(); // a second stop is harmless
    }

    [Fact]
    public async Task RegisterAsync_with_user_9999_throws_RegistrationException()
    {
        TestServer server = TestServer.FromEnvironment();
        using var limit = new CancellationTokenSource(Patience);
        var refused = new Account("9999", "wrong", server.Host, server.Port);
        var failure = await Assert.ThrowsAsync<RegistrationException>(() => Phone.RegisterAsync(refused, MediaOptions.Synthetic, limit.Token));
        Assert.Equal(RegistrationState.Failed, failure.Registration.State);
    }

    [Fact]
    public async Task A_command_the_core_refuses_with_wrong_state_throws_PhoneException_with_that_error()
    {
        var fake = new FakeCore();
        await using var phone = new Phone(fake, MediaOptions.Custom);
        fake.SendRegistration(FakeCore.Registered);
        CallSnapshot snapshot = FakeCore.Answered(FakeCore.Incoming(1));
        fake.SendCall(CoreChange.Created, snapshot);
        await Eventually(() => phone.ActiveCall is not null, "the call");
        Call call = phone.ActiveCall!;

        fake.Refuse("hold", PhoneError.WrongState);
        var refused = Assert.Throws<PhoneException>(() => call.Hold());
        Assert.Equal(PhoneError.WrongState, refused.Error);
        Assert.Equal(CallState.Active, call.State); // a refused command changes nothing
        Assert.False(call.IsOnHold);
        Assert.Contains("hold:1", fake.Commands);
    }

    [Fact]
    public async Task MediaOptions_choose_the_inputs_of_the_next_call_and_Automatic_is_refused_before_anything_starts()
    {
        var custom = new FakeCore();
        await using (new Phone(custom, MediaOptions.Custom)) { }
        Assert.Equal((0, 0), custom.Inputs);

        var synthetic = new FakeCore();
        await using (new Phone(synthetic, MediaOptions.Synthetic)) { }
        Assert.Equal((1, 1), synthetic.Inputs);

        var automatic = new FakeCore();
        Assert.Throws<PlatformNotSupportedException>(() => new Phone(automatic, MediaOptions.Automatic));
        Assert.Empty(automatic.Commands);
        Assert.Throws<PlatformNotSupportedException>(() => new Phone(new Account("2001", "x", "127.0.0.1"), MediaOptions.Automatic));
    }

    [Fact]
    public async Task The_mute_and_camera_switches_reach_the_core_tell_PropertyChanged_and_keep_their_value_when_refused()
    {
        var fake = new FakeCore();
        await using var phone = new Phone(fake, MediaOptions.Custom);
        var changes = new Changes(phone);
        Assert.False(phone.IsMuted);
        Assert.True(phone.IsCameraEnabled);

        phone.IsMuted = true;
        phone.IsCameraEnabled = false;
        Assert.True(phone.IsMuted);
        Assert.False(phone.IsCameraEnabled);
        Assert.Contains("mute:True", fake.Commands);
        Assert.Contains("camera:False", fake.Commands);
        await Eventually(() => changes.Names.Contains("IsMuted") && changes.Names.Contains("IsCameraEnabled"), "PropertyChanged of both switches");

        fake.Refuse("mute", PhoneError.Stopped);
        var refused = Assert.Throws<PhoneException>(() => phone.IsMuted = false);
        Assert.Equal(PhoneError.Stopped, refused.Error);
        Assert.True(phone.IsMuted);
    }

    [Fact]
    public async Task A_created_event_that_comes_before_the_dial_returns_gives_one_call_object()
    {
        var fake = new FakeCore { CreatedBeforeDialReturns = true };
        await using var phone = new Phone(fake, MediaOptions.Custom);
        fake.SendRegistration(FakeCore.Registered);

        Call call = phone.StartCall("2003", video: false);
        await Eventually(() => phone.Calls.Count == 1, "the call in Calls");
        Assert.Same(call, phone.Calls[0]);
        Assert.Same(call, phone.ActiveCall);
        Assert.Equal(CallState.Calling, call.State);
        Assert.Equal("2003", call.Remote);
        Assert.False(call.HasVideo);
        Assert.Equal("call-id-1", call.SipCallId);

        // And the other order: the id first, the event after.
        fake.CreatedBeforeDialReturns = false;
        fake.SendCall(CoreChange.Ended, FakeCore.Ended(FakeCore.Outgoing(1, "2003") with { Video = false }, CallEndKind.Cancelled));
        await Eventually(() => call.State == CallState.Ended, "ended");
        Call second = phone.StartCall("2005");
        Assert.Equal(CallState.Calling, second.State);
        Assert.DoesNotContain(second, phone.Calls); // listed when the Core's created event has been applied
        fake.SendCall(CoreChange.Created, FakeCore.Outgoing(2, "2005"));
        await Eventually(() => phone.Calls.Count == 2, "the second call in Calls");
        Assert.Same(second, phone.Calls[1]);
    }

    private sealed class RecordingContext : SynchronizationContext
    {
        public int Posts;

        public override void Post(SendOrPostCallback d, object? state)
        {
            Interlocked.Increment(ref Posts);
            ThreadPool.QueueUserWorkItem(_ =>
            {
                SynchronizationContext? before = Current;
                SetSynchronizationContext(this);
                try { d(state); }
                finally { SetSynchronizationContext(before); }
            });
        }
    }

    [Fact]
    public async Task PropertyChanged_is_raised_on_the_context_the_phone_was_made_on_or_else_off_the_calling_thread()
    {
        // With a context.
        var context = new RecordingContext();
        var before = SynchronizationContext.Current;
        SynchronizationContext.SetSynchronizationContext(context);
        var fake = new FakeCore();
        Phone phone;
        try { phone = new Phone(fake, MediaOptions.Custom); }
        finally { SynchronizationContext.SetSynchronizationContext(before); }
        await using (phone)
        {
            var inContext = new List<bool>();
            phone.PropertyChanged += (_, _) => { lock (inContext) inContext.Add(SynchronizationContext.Current == context); };
            fake.SendRegistration(FakeCore.Registered);
            fake.SendCall(CoreChange.Created, FakeCore.Incoming(1));
            await Eventually(() => phone.IncomingCall is not null && context.Posts >= 2, "events applied and posted");
            await Eventually(() => { lock (inContext) return inContext.Count >= 3; }, "the handler ran");
            lock (inContext) Assert.All(inContext, ran => Assert.True(ran));
        }

        // Without one: the loop's thread, which is not this one.
        SynchronizationContext.SetSynchronizationContext(null);
        try
        {
            var plainFake = new FakeCore();
            await using var plain = new Phone(plainFake, MediaOptions.Custom);
            int testThread = Environment.CurrentManagedThreadId;
            var threads = new List<(int Thread, bool HasContext)>();
            using var ran = new ManualResetEventSlim();
            plain.PropertyChanged += (_, _) =>
            {
                lock (threads) threads.Add((Environment.CurrentManagedThreadId, SynchronizationContext.Current is not null));
                ran.Set();
            };
            plainFake.SendRegistration(FakeCore.Registered);
            // This thread blocks here, so a handler that runs meanwhile cannot be running on it.
            Assert.True(ran.Wait(Patience), "the handler did not run");
            lock (threads) Assert.All(threads, t => { Assert.NotEqual(testThread, t.Thread); Assert.False(t.HasContext); });
        }
        finally
        {
            SynchronizationContext.SetSynchronizationContext(before);
        }
    }
}
