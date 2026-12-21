using System.Collections.Concurrent;
using System.Threading.Channels;
using WiseSip.Internal;
using WiseSip.Tests.Conformance;
using Xunit;

namespace WiseSip.Tests;

/// <summary>Accounts on the real library and the test proxy: commands that name their call, and callbacks that others wait for.</summary>
public sealed partial class AccountsTests
{
    private const int MicrophoneHz = 1000;

    /// <summary>What a far end is given of a call.</summary>
    private sealed record Given(bool OnHold, bool Microphone, bool Camera);

    /// <summary>
    /// Reads the audio and the pictures of a far end's call, on a thread of its own, straight from the queues that the Core's callbacks
    /// fill. A call keeps only its newest picture, and its streams are read on threads of the pool: when none is free, a reader
    /// of them finds less than was given (the tests block handlers, and each takes a thread of the pool).
    /// </summary>
    private sealed class FarEar
    {
        private readonly object _gate = new();
        private readonly List<short> _samples = new();
        private readonly Call _call;
        private int _rate, _pictures;

        public FarEar(Call call)
        {
            _call = call;
            CallMedia media = call.Owner.MediaFor(call.Id);
            ChannelReader<AudioFrame> audio = Reader<AudioFrame>(media, "_audio");
            ChannelReader<VideoFrame> video = Reader<VideoFrame>(media, "_video");
            new Thread(() =>
            {
                while (!audio.Completion.IsCompleted || !video.Completion.IsCompleted)
                {
                    while (audio.TryRead(out AudioFrame frame))
                    {
                        lock (_gate)
                        {
                            _rate = frame.SampleRate;
                            _samples.AddRange(frame.Samples.ToArray());
                        }
                    }
                    while (video.TryRead(out VideoFrame? picture))
                    {
                        picture.Dispose();
                        lock (_gate) _pictures++;
                    }
                    Thread.Sleep(2); // a picture comes every 67 ms
                }
            }) { IsBackground = true }.Start();
        }

        public static ChannelReader<T> Reader<T>(CallMedia media, string field) =>
            ((Channel<T>)typeof(CallMedia).GetField(field, System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)!.GetValue(media)!).Reader;

        /// <summary>What comes in the next 600 ms.</summary>
        public Task<Given> Next() => Task.Factory.StartNew(() =>
        {
            lock (_gate)
            {
                _samples.Clear();
                _pictures = 0;
            }
            Thread.Sleep(600); // not a timer, which needs a thread of the pool too
            lock (_gate)
            {
                double power = _rate == 0 ? 0 : ScenarioRunner.Goertzel.Power(_samples.ToArray(), MicrophoneHz, _rate);
                return new Given(_call.IsRemoteOnHold, power > ScenarioRunner.Goertzel.TonePresent / 4, _pictures >= 3);
            }
        }, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);

        public async Task Until(Given wanted, string when)
        {
            var clock = System.Diagnostics.Stopwatch.StartNew();
            Given last;
            do
            {
                last = await Next();
                if (last == wanted) return;
            }
            while (clock.Elapsed < Patience);
            throw new Xunit.Sdk.XunitException($"{when}: the far end is given {last}, not {wanted}");
        }
    }

    private static async Task Until(Func<Task<bool>> condition, string what)
    {
        var clock = System.Diagnostics.Stopwatch.StartNew();
        while (!await condition())
        {
            if (clock.Elapsed > Patience) throw new Xunit.Sdk.XunitException($"timed out waiting for: {what}");
            await Task.Delay(20);
        }
    }

    [Fact]
    public async Task The_far_ear_misses_no_picture_and_no_tone_when_no_thread_of_the_pool_is_free()
    {
        await using var phone = new Phone(new FakeCore(), MediaOptions.Custom);
        Call call = phone.StartCall("2003");
        CallMedia media = phone.MediaFor(call.Id);
        var ear = new FarEar(call);
        await Task.Delay(100);
        using var release = new ManualResetEventSlim();
        // On a thread of its own, and nothing awaited: this test needs no thread of the pool while it takes them all.
        Given? given = await Task.Factory.StartNew(() =>
        {
            ThreadPool.GetMinThreads(out int threads, out _);
            var blockers = new CountdownEvent(threads + 40); // the pool adds a thread or two a second, and each gets one of these
            for (int n = 0; n < threads + 40; n++)
            {
                ThreadPool.QueueUserWorkItem(_ =>
                {
                    release.Wait(Patience);
                    blockers.Signal();
                });
            }
            bool over = false;
            var core = new Thread(() => // what the Core's callbacks do: 50 audio frames and 15 pictures a second
            {
                var tone = new short[160];
                for (int n = 0; n < tone.Length; n++) tone[n] = (short)(8000 * Math.Sin(2 * Math.PI * MicrophoneHz * n / 8000));
                for (int tick = 0; !Volatile.Read(ref over); tick++)
                {
                    media.PostAudio(new AudioFrame(tone, 8000));
                    if (tick % 3 == 0) media.PostVideo(new VideoFrame(0, 640, 480));
                    Thread.Sleep(20);
                }
            }) { IsBackground = true };
            core.Start();
            try
            {
                Task<Given> next = ear.Next();
                return next.Wait(TimeSpan.FromSeconds(3)) ? next.Result : null;
            }
            finally
            {
                Volatile.Write(ref over, true);
                core.Join();
                release.Set();
                blockers.Wait(Patience);
            }
        }, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);

        Assert.Equal(new Given(OnHold: false, Microphone: true, Camera: true), given);
    }

    private static nint KeyOf(Phone phone) => ((IPhoneKey)phone.Core).Key;

    // ---- R9: a command names its call --------------------------------------------------------------

    [Theory]
    [InlineData("hold")]
    [InlineData("focus")]
    [InlineData("split")]
    [InlineData("merge")]
    public async Task R9_a_command_for_a_call_whose_end_the_SDK_has_not_applied_changes_nothing_of_the_phones_next_call(string command)
    {
        using var telling = new ManualResetEventSlim(); // before the rig: disposed after it, when no handler runs any more
        using var release = new ManualResetEventSlim();
        await using var rig = new RealRig(MicrophoneHz);
        Phone x = await rig.FarEnd("8412", video: true);
        Phone y = await rig.FarEnd("8414", video: true);
        (Phone a, Call old) = await rig.Call("8411", "8412", video: true);
        (Phone b, Call other) = await rig.Call("8413", "8414", video: true);
        try
        {
            // The loop of a's phone is held up in a handler, so nothing after it is applied.
            await WaitFor(() => old.Mode == LegMode.Held, "the old call is held for the other");
            old.PropertyChanged += (_, _) =>
            {
                telling.Set();
                release.Wait(Patience * 3);
            };
            Assert.True(a.PostMode(LegMode.Private));
            Assert.True(telling.Wait(Patience));

            // In the Core the old call ends, and the next one is answered.
            Call atX = x.Calls.Single();
            old.HangUp();
            await atX.WaitEndedAsync().WaitAsync(Patience);
            // It is dialled once, at once: the Core may still be ending the old call, and the next one rings after that. It is
            // neither lost nor refused.
            Call next = x.StartCall("8411");
            ulong id = old.Id + 1;
            bool answered = false;
            await WaitFor(() => (answered = Refusal(() => a.Core.Answer(id, true)) is null) || next.State == CallState.Ended, "the next call rings in the Core");
            Assert.True(answered, $"the next call did not ring: {next.End}");
            await next.WaitConnectedAsync().WaitAsync(Patience);
            var ear = new FarEar(next);
            var otherEar = new FarEar(y.Calls.Single());
            var open = new Given(OnHold: false, Microphone: true, Camera: true);
            var closed = new Given(OnHold: true, Microphone: false, Camera: false);
            await ear.Until(open, "the next call is private");
            Assert.Equal((CallState.Active, old), (old.State, a.ActiveCall)); // all the SDK knows

            // Where the old function would change the next call.
            Given expected = open, expectedOther = closed;
            if (command == "focus")
            {
                rig.Native.Focus(KeyOf(b), other.Id);
                (expected, expectedOther) = (closed, open);
            }
            if (command == "split")
            {
                rig.Native.Merge(new[] { (KeyOf(a), id), (KeyOf(b), other.Id) });
                expectedOther = open;
            }
            await ear.Until(expected, "before the command");
            await otherEar.Until(expectedOther, "the other call before the command");
            (nint, LegMode)[] modes = rig.Modes.ToArray();

            PhoneError? answer = Refusal(() =>
            {
                switch (command)
                {
                    case "hold": rig.Accounts.Hold(old); break;
                    case "focus": rig.Accounts.Focus(old); break;
                    case "split": rig.Accounts.Split(old); break;
                    default: rig.Accounts.Merge(new[] { other, old }); break;
                }
            });
            await Task.Delay(500); // the time a change needs to show

            Assert.Equal((expected, expectedOther), (await ear.Next(), await otherEar.Next()));
            Assert.Equal(modes, rig.Modes.ToArray());
            Assert.Equal((PhoneError.NoSuchCall, 1), (answer, rig.Spy.Made)); // the Core's answer, not the SDK's

            release.Set();
            await WaitFor(() => a.ActiveCall is { State: CallState.Active } now && now.Id == id, "the SDK catches up");
            Assert.Equal((CallState.Ended, LegMode.Idle), (old.State, old.Mode));
            Assert.Null(Refusal(() => rig.Accounts.Focus(a.ActiveCall!)));
            Assert.Equal(PhoneError.NoSuchCall, Refusal(() => rig.Accounts.Focus(old)));
        }
        finally
        {
            release.Set();
        }
    }

    // ---- R12: a merge that waits already, then a stop or a removal ----------------------------------

    /// <summary>Whether some other thread holds the lock of the accounts or the phone.</summary>
    private static bool Locked(object owner)
    {
        object gate = owner.GetType().GetField("_gate", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)!.GetValue(owner)!;
        if (!Monitor.TryEnter(gate)) return true;
        Monitor.Exit(gate);
        return false;
    }

    [Theory]
    [InlineData(true, false)]
    [InlineData(true, true)]
    [InlineData(false, false)]
    [InlineData(false, true)]
    public async Task R12_while_a_merge_waits_for_one_phone_another_phone_of_it_is_stopped_or_removed(bool otherFirst, bool remove)
    {
        using var held = new ManualResetEventSlim(); // before the rig: disposed after it, when no thread uses them any more
        using var release = new ManualResetEventSlim();
        await using var rig = new RealRig();
        await rig.FarEnd("8482");
        await rig.FarEnd("8484");
        (Phone other, Call a) = await rig.Call("8481", "8482");
        (Phone waitedFor, Call b) = await rig.Call("8483", "8484");
        await WaitFor(() => a.Mode == LegMode.Held && b.Mode == LegMode.Private, "both calls in the Bridge");
        var holder = new Thread(() => // holds the lock the merge needs; that phone is not being stopped
        {
            waitedFor.EnterRouting();
            held.Set();
            release.Wait(Patience);
            waitedFor.ExitRouting();
        }) { IsBackground = true };
        holder.Start();
        try
        {
            Assert.True(held.Wait(Patience));
            Task<PhoneError?> merge = Task.Run(() => Refusal(() => rig.Accounts.Merge(otherFirst ? new[] { a, b } : new[] { b, a })));
            await WaitFor(() => Locked(rig.Accounts), "the merge has begun");
            await Task.Delay(100); // it is at the held lock
            Assert.False(merge.IsCompleted, "the merge did not wait");

            // The outer task is over when the call has returned, the inner one when the phone has stopped.
            Task<Task> asked = Task.Factory.StartNew(
                () => remove ? rig.Accounts.RemoveAsync(RealRig.User("8481")) : other.StopAsync(), CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);
            rig.Spy.Freed = () => asked is { IsCompletedSuccessfully: true, Result.IsCompleted: true };
            // Only the stop of a phone whose lock the merge has not taken yet goes first; the merge is then refused. Else the merge does.
            bool stopFirst = !otherFirst && !remove;
            if (stopFirst) await (await asked.WaitAsync(Patience)).WaitAsync(Patience); // stopped and freed while the merge waits
            else await Task.Delay(300);
            Assert.Equal((stopFirst, false), (asked.IsCompleted, merge.IsCompleted));

            release.Set();
            PhoneError? answer = await merge.WaitAsync(Patience);
            await (await asked.WaitAsync(Patience)).WaitAsync(Patience);
            Assert.Equal(
                (stopFirst ? PhoneError.Stopped : null, stopFirst ? 0 : 1, 0),
                (answer, rig.Spy.Made, rig.Spy.OnFreed));
            Assert.Equal(remove ? PhoneError.NoSuchCall : PhoneError.Stopped, Refusal(() => rig.Accounts.Merge(new[] { b, a })));
            Assert.Null(Refusal(() => rig.Accounts.Focus(b))); // the phone that was waited for goes on
        }
        finally
        {
            release.Set();
        }
    }

    // ---- R8: the Core decides what is done already -------------------------------------------------

    [Fact]
    public async Task R8_a_command_is_given_to_the_Core_also_when_the_SDK_sees_it_done()
    {
        await using var rig = new Rig();
        await AddOffContext(rig);
        await using IAsyncEnumerator<AccountEvent> events = rig.Accounts.Events.GetAsyncEnumerator();
        Call call = await Private(rig, events);
        rig.Accounts.Focus(call);
        rig.Accounts.Focus(call);
        rig.Bridge.SendMode(101, LegMode.Held);
        rig.AliceCore.SendCall(CoreChange.Held, FakeCore.Answered(FakeCore.Outgoing(1)) with { Held = true });
        await WaitFor(() => call is { Mode: LegMode.Held, IsOnHold: true }, "the call is held");
        rig.Accounts.Hold(call);
        rig.Accounts.Hold(call);
        rig.Bridge.SendMode(101, LegMode.Merged);
        await WaitFor(() => call.Mode == LegMode.Merged, "the call is merged");
        rig.Accounts.Merge(new[] { call });
        rig.Bridge.SendMode(101, LegMode.Private);
        await WaitFor(() => call.Mode == LegMode.Private, "the call is private");
        rig.Accounts.Split(call);

        Assert.Equal(
            new[] { "focus:101/1", "focus:101/1", "hold:101/1", "hold:101/1", "merge:101/1", "split:101/1" }, rig.Bridge.Commands.Where(Routing));
    }

    [Fact]
    public async Task R8_a_hold_of_a_held_call_is_accepted_and_the_call_stays_held_until_the_focus()
    {
        await using var rig = new RealRig(MicrophoneHz);
        Phone far = await rig.FarEnd("8442", video: true);
        (_, Call call) = await rig.Call("8441", "8442", video: true);
        var ear = new FarEar(far.Calls.Single());
        await ear.Until(new Given(false, true, true), "before the hold");

        Assert.Null(Refusal(() => rig.Accounts.Hold(call)));
        Assert.Null(Refusal(() => rig.Accounts.Hold(call)));
        await ear.Until(new Given(true, false, false), "after the hold");
        Assert.Null(Refusal(() => rig.Accounts.Hold(call)));
        Assert.Equal(new Given(true, false, false), await ear.Next());
        Assert.Equal(LegMode.Held, call.Mode);
        Assert.Null(Refusal(() => rig.Accounts.Focus(call)));
        await ear.Until(new Given(false, true, true), "after the focus");
        Assert.Equal(6 - 2, rig.Spy.Made);
    }

    // ---- R17: a device that hangs ---------------------------------------------------------------------

    /// <summary>A microphone that goes on giving its tone whatever it is told, and never closes before <paramref name="release"/>.</summary>
    private sealed class HungMicrophone(Hold release) : WiseSip.Windows.IAudioDriver, IDisposable
    {
        private volatile bool _over;
        private Thread? _thread;
        public WiseSip.Windows.BridgeMedia? Media;
        public int Closing;
        public volatile bool Later; // it gives the other tone from now on

        public Task StartAsync(bool microphone, CancellationToken cancellationToken = default)
        {
            _thread = new Thread(() =>
            {
                for (long at = 0; !_over; at += 160, Thread.Sleep(18)) Media?.OnMicrophone(Tone(Later ? LaterHz : EarlierHz, 160, at), 8000, 1);
            }) { IsBackground = true };
            _thread.Start();
            return Task.CompletedTask;
        }

        public void Stop()
        {
            Interlocked.Increment(ref Closing);
            release.Task.Wait();
        }

        public void Play(ReadOnlyMemory<short> samples, int sampleRate) { }

        public void Dispose()
        {
            _over = true;
            _thread?.Join();
        }
    }

    [Theory]
    [InlineData("remove", "8961", "8962")]
    [InlineData("stop", "8963", "8964")]
    public async Task R17_with_a_microphone_that_hangs_the_far_end_hears_nothing_after_a_removal_or_a_stop(string how, string user, string target)
    {
        await using var rig = new RealRig();
        using var release = new Hold();
        using var microphone = new HungMicrophone(release);
        var failed = new System.Collections.Concurrent.ConcurrentQueue<string>();
        microphone.Media = new WiseSip.Windows.BridgeMedia(microphone, rig.Accounts);
        microphone.Media.DeviceFailed += (device, why) => failed.Enqueue($"{device}: {why.Message}");
        Phone far = await rig.FarEnd(target);
        await rig.Call(user, target);
        Call heard = far.Calls.Single();
        var tape = new FarTape(heard);
        await WaitFor(() => tape.Heard(EarlierHz) >= 10, "the far end hears the microphone");

        Task stop = how == "stop" ? rig.Accounts.StopAsync() : rig.Accounts.RemoveAsync(RealRig.User(user));
        microphone.Later = true; // sound from before may still be on its way to the far end, and is another tone
        int pushed = Volatile.Read(ref rig.Spy.Pushed);
        await heard.WaitEndedAsync().WaitAsync(Patience);
        await stop.WaitAsync(Patience);
        await Task.Delay(600);

        Assert.Equal(0, tape.Heard(LaterHz));
        Assert.InRange(Volatile.Read(ref rig.Spy.Pushed), pushed, pushed + 1); // one that was in hand
        Assert.Equal(1, Volatile.Read(ref microphone.Closing));
        Assert.Empty(failed);
    }

    // ---- R7, R13: modes that are late, or that were left out ----------------------------------------

    [Fact]
    public async Task R13_an_idle_that_comes_when_the_next_call_is_active_already_is_ignored()
    {
        await using var rig = new Rig();
        await AddOffContext(rig);
        await using IAsyncEnumerator<AccountEvent> events = rig.Accounts.Events.GetAsyncEnumerator();
        Call first = await Private(rig, events);

        rig.AliceCore.SendCall(CoreChange.Ended, OverNow);
        rig.AliceCore.SendCall(CoreChange.Created, FakeCore.Outgoing(2));
        rig.AliceCore.SendCall(CoreChange.Answered, FakeCore.Answered(FakeCore.Outgoing(2)));
        rig.Bridge.SendMode(101, LegMode.Idle); // the first call's
        rig.Bridge.SendMode(101, LegMode.Merged); // the second call's only one that was told
        rig.AliceCore.SendCall(CoreChange.Ended, FakeCore.Ended(FakeCore.Answered(FakeCore.Outgoing(2)), CallEndKind.RemoteHangup));
        rig.AliceCore.SendCall(CoreChange.Created, FakeCore.Outgoing(3)); // a short call: none but its idle
        rig.AliceCore.SendCall(CoreChange.Answered, FakeCore.Answered(FakeCore.Outgoing(3)));
        rig.AliceCore.SendCall(CoreChange.Ended, FakeCore.Ended(FakeCore.Answered(FakeCore.Outgoing(3)), CallEndKind.RemoteHangup));
        rig.Bridge.SendMode(101, LegMode.Idle);
        rig.Bridge.SendMode(101, LegMode.Idle);
        await rig.Accounts.StopAsync().WaitAsync(Patience);

        var told = new List<string>();
        while (await events.MoveNextAsync())
        {
            AccountEvent e = events.Current;
            if (e.Call is { } call) told.Add($"{call.Id}:{(e.Kind == AccountEventKind.Mode ? e.Mode : "call")}");
        }
        Assert.Equal(new[] { "1:Idle", "1:call", "2:call", "2:call", "2:Merged", "2:Idle", "2:call", "3:call", "3:call", "3:call" }, told);
        Assert.Equal(LegMode.Idle, first.Mode);
    }

    // ---- What waits for what ------------------------------------------------------------------------

    public static IEnumerable<object[]> Waits() =>
        from how in new[] { "a blocked handler", "a slow handler", "a blocked callback", "a slow callback" }
        from action in new[] { "a hang-up", "a remote hang-up", "the phone's stop", "the removal", "the accounts' stop" }
        select new object[] { how, action };

    [Theory]
    [MemberData(nameof(Waits))]
    public async Task While_a_mode_is_being_told_no_end_and_no_stop_hangs_and_the_order_of_the_end_holds(string how, string action)
    {
        bool blocked = how.Contains("blocked"), callback = how.Contains("callback"), stops = !action.Contains("hang-up");
        using var telling = new ManualResetEventSlim(); // before the rig: disposed after it, when no handler runs any more
        using var release = new ManualResetEventSlim();
        await using var rig = new RealRig();
        try
        {
            void Hold()
            {
                telling.Set();
                if (blocked) release.Wait(Patience * 3);
                else Thread.Sleep(400);
            }
            await rig.FarEnd("8454");
            Phone far = await rig.FarEnd("8452");
            (_, Call other) = await rig.Call("8453", "8454"); // of another phone, which goes on
            await WaitFor(() => other.Mode == LegMode.Private, "the other call's mode");
            Phone phone = await Task.Run(() => rig.Accounts.Add(RealRig.User("8451")));
            await phone.Settled.WaitAsync(Patience);
            nint key = KeyOf(phone);
            if (callback)
            {
                rig.OnMode = (named, _) =>
                {
                    if (named == key) Hold();
                };
            }
            Call call = rig.Accounts.StartCall(RealRig.User("8451"), "8452", video: false);
            var notices = new Notices(call);
            if (!callback)
            {
                call.PropertyChanged += (_, e) =>
                {
                    if (e.PropertyName == nameof(Call.Mode)) Hold();
                };
            }
            Assert.True(telling.Wait(Patience), "no mode came");
            Call atFar = far.Calls.Single();
            await atFar.WaitConnectedAsync().WaitAsync(Patience);
            // Not right after the answer: the Core can miss a hang-up that comes with it (M13.10).
            await Until(async () => await atFar.GetStatsAsync() is { AudioRtpReceived: > 5 }, "audio at the far end");

            Task acting = Task.Run(() => action switch
            {
                "a hang-up" => Task.Run(call.HangUp),
                "a remote hang-up" => Task.Run(atFar.HangUp),
                "the phone's stop" => phone.StopAsync(),
                "the removal" => rig.Accounts.RemoveAsync(RealRig.User("8451")),
                _ => rig.Accounts.StopAsync(),
            });
            await atFar.WaitEndedAsync().WaitAsync(Patience); // whatever is held up, the call ends
            if (blocked)
            {
                if (!stops) await acting.WaitAsync(Patience);
                else if (!callback) await phone.Core.StopAsync().WaitAsync(Patience); // a handler holds up no callback, so not the Core's stop
                if (action != "the accounts' stop")
                {
                    Assert.Null(await Task.Run(() => Refusal(() => rig.Accounts.Focus(other))).WaitAsync(TimeSpan.FromSeconds(2)));
                    Assert.Equal(2, (await Task.Run(() => rig.Accounts.List).WaitAsync(TimeSpan.FromSeconds(2))).Count + (action == "the removal" ? 1 : 0));
                    Assert.Null(await Task.Run(() => Refusal(() => rig.Accounts.Add(RealRig.User("8455")))).WaitAsync(TimeSpan.FromSeconds(2)));
                }
                Assert.False(stops && acting.IsCompleted, "the stop did not wait for what is held up");
                Assert.NotEqual(CallState.Ended, call.State);
            }
            release.Set();
            await acting.WaitAsync(Patience);
            if (await Task.WhenAny(call.WaitEndedAsync(), Task.Delay(Patience)) is Task<CallEnd> == false)
            {
                throw new Xunit.Sdk.XunitException($"no end was told; the Core has the call: {await call.GetStatsAsync() is not null}; the far end: {atFar.End}");
            }
            await rig.Accounts.StopAsync().WaitAsync(Patience);

            var told = new List<(AccountEventKind Kind, LegMode? Mode)>();
            await foreach (AccountEvent e in rig.Accounts.Events)
            {
                if (e.Call == call) told.Add((e.Kind, e.Mode));
            }
            Assert.Equal(new (AccountEventKind, LegMode?)[] { (AccountEventKind.Mode, LegMode.Idle), (AccountEventKind.Call, null) }, told.TakeLast(2));
            Assert.Equal(LegMode.Private, told.First(e => e.Kind == AccountEventKind.Mode).Mode);
            Assert.Single(told, e => e.Mode == LegMode.Idle);
            Assert.Equal(("State", CallState.Ended, LegMode.Idle), notices.Seen[^1]);
        }
        finally
        {
            release.Set();
        }
    }

    [Fact]
    public async Task Audio_is_pushed_to_the_Bridge_in_its_callbacks_also_while_everything_stops()
    {
        await using var rig = new RealRig();
        await rig.FarEnd("8462");
        int pushed = 0, refused = 0;
        void Push()
        {
            if (Refusal(() => rig.Native.PushAudio(new short[160], 8000, 1)) is null) Interlocked.Increment(ref pushed);
            else Interlocked.Increment(ref refused);
        }
        rig.OnMode = (_, _) => Push();
        rig.Native.Audio += (_, _) => Push();
        (_, Call call) = await rig.Call("8461", "8462");
        await WaitFor(() => call.Mode == LegMode.Private && Volatile.Read(ref pushed) > 10, "audio pushed in the callbacks");

        await rig.Accounts.StopAsync().WaitAsync(Patience);
        Assert.Equal(PhoneError.Stopped, Refusal(() => rig.Accounts.PushAudio(new short[160], 8000, 1)));
    }

    [Fact]
    public async Task A_stop_the_Core_refused_keeps_the_callback_context_and_the_queue()
    {
        await using var rig = new RealRig();
        await rig.FarEnd("8472");
        NativeBridgeCore bridge = NativeBridgeCore.Start(0);
        CoreBridge core = CoreBridge.Start(RealRig.User("8471"), bridge.Pointer);
        nint phone = core.Key;
        var refused = new TaskCompletionSource<Exception?>(TaskCreationOptions.RunContinuationsAsynchronously);
        bridge.Mode += (_, _) => // in a callback the Core refuses the stop
        {
            try
            {
                typeof(CoreBridge).GetMethod("StopCore", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)!.Invoke(core, null);
                refused.TrySetResult(null);
            }
            catch (System.Reflection.TargetInvocationException e)
            {
                refused.TrySetResult(e.InnerException);
            }
        };
        await WaitFor(() => Refusal(() => core.Dial("8472", false)) is null, "the dial");

        Exception? why = await refused.Task.WaitAsync(Patience);
        bool alive = core.CallbackContextAlive, open = core.Post(new CoreInput(null, LegMode.Idle));
        Assert.Equal(0, NativeRelease(phone)); // the Core's phone still runs: it is stopped here
        await bridge.StopAsync().WaitAsync(Patience);
        Assert.Equal((PhoneError.InCallback, true, true), ((why as PhoneException)?.Error, alive, open));
    }

    private static int NativeRelease(nint phone) => Native.NativeMethods.ws_phone_stop(phone);

    // ---- Stops overlap ------------------------------------------------------------------------------

    /// <summary>A registrar that can fall silent, and notes when each user first asks to be unregistered.</summary>
    private sealed class Registrar : IDisposable
    {
        private readonly System.Net.Sockets.UdpClient _socket = new(new System.Net.IPEndPoint(System.Net.IPAddress.Loopback, 0));
        private readonly System.Diagnostics.Stopwatch _clock = System.Diagnostics.Stopwatch.StartNew();
        public readonly ConcurrentDictionary<string, TimeSpan> Unregistered = new();
        public volatile bool Silent;
        public int Port => ((System.Net.IPEndPoint)_socket.Client.LocalEndPoint!).Port;

        public Registrar() => new Thread(() =>
        {
            var from = new System.Net.IPEndPoint(System.Net.IPAddress.Any, 0);
            try
            {
                while (true)
                {
                    string[] lines = System.Text.Encoding.UTF8.GetString(_socket.Receive(ref from)).Split("\r\n");
                    if (!lines[0].StartsWith("REGISTER", StringComparison.Ordinal)) continue;
                    string Header(string name) => lines.First(l => l.StartsWith(name + ":", StringComparison.OrdinalIgnoreCase));
                    if (lines.Any(l => l.Replace(" ", "").Equals("Expires:0", StringComparison.OrdinalIgnoreCase) || l.EndsWith("expires=0", StringComparison.Ordinal)))
                    {
                        Unregistered.TryAdd(Header("From").Split("sip:")[1].Split('@')[0], _clock.Elapsed);
                    }
                    if (Silent) continue;
                    string answer = string.Join("\r\n", new[] { "SIP/2.0 200 OK" }
                        .Concat(lines.Where(l => l.StartsWith("Via:", StringComparison.OrdinalIgnoreCase)))
                        .Concat(new[] { Header("From"), Header("To") + ";tag=r", Header("Call-ID"), Header("CSeq"), "Expires: 300", "Content-Length: 0", "", "" }));
                    byte[] bytes = System.Text.Encoding.UTF8.GetBytes(answer);
                    _socket.Send(bytes, bytes.Length, from);
                }
            }
            catch (Exception e) when (e is System.Net.Sockets.SocketException or ObjectDisposedException)
            {
                // Disposed.
            }
        }) { IsBackground = true }.Start();

        public void Dispose() => _socket.Dispose();
    }

    [Fact]
    public async Task Every_phone_is_asked_to_stop_at_once_however_many_there_are_and_however_silent_their_server_is()
    {
        using var registrar = new Registrar();
        int count = Environment.ProcessorCount + 8; // more than the pool has threads at first
        await using var accounts = new Accounts(MediaOptions.Synthetic);
        var phones = new List<Phone>();
        for (int n = 0; n < count; n++) phones.Add(accounts.Add(new Account($"{8600 + n}", "x", "127.0.0.1", registrar.Port)));
        foreach (Phone phone in phones) Assert.Equal(RegistrationState.Registered, (await phone.Settled.WaitAsync(Patience)).State);
        registrar.Silent = true;

        var clock = System.Diagnostics.Stopwatch.StartNew();
        await accounts.StopAsync().WaitAsync(TimeSpan.FromSeconds(60));

        Assert.Equal(count, registrar.Unregistered.Count);
        TimeSpan spread = registrar.Unregistered.Values.Max() - registrar.Unregistered.Values.Min();
        Assert.True(spread < TimeSpan.FromSeconds(1), $"the phones were asked over {spread.TotalSeconds:0.0} s; the stop took {clock.Elapsed.TotalSeconds:0.0} s");
        Assert.True(clock.Elapsed < TimeSpan.FromSeconds(9), $"the stop took {clock.Elapsed.TotalSeconds:0.0} s");
    }

    [Fact]
    public async Task Every_phone_is_asked_to_stop_before_any_has_stopped_and_the_first_failure_in_account_order_is_thrown()
    {
        var (accounts, bridge, alice, bobCore) = GatedRig();
        alice.Fail = true; // with Busy, after Bob's
        bobCore.Refuse("stop", PhoneError.Unknown);
        accounts.Add(Alice);
        accounts.Add(Bob);

        Task stopping = accounts.StopAsync();
        bool asked = await Task.Run(() => SpinWait.SpinUntil(() => bobCore.Commands.Contains("stop"), TimeSpan.FromSeconds(3)));
        bool early = bridge.Commands.Contains("stop");
        alice.Gate.SetResult();

        Assert.Equal(PhoneError.Busy, (await Assert.ThrowsAsync<PhoneException>(() => stopping.WaitAsync(Patience))).Error);
        Assert.Equal((true, false), (asked, early));
        Assert.Contains("stop", bridge.Commands);
    }

    // ---- Storms -------------------------------------------------------------------------------------

    /// <summary>How many rounds a storm has; WISESIP_TEST_STORM says more for a longer run.</summary>
    private static int Rounds(int least) =>
        int.TryParse(Environment.GetEnvironmentVariable("WISESIP_TEST_STORM"), out int more) ? Math.Max(least, more) : least;

    /// <summary>What a storm's dials came to besides the answered calls.</summary>
    private sealed class Dials
    {
        /// <summary>Calls refused before an answer: right after a call the far end may still be ending it.</summary>
        public int Failed;

        /// <summary>Calls of which nothing was told for two seconds. There is no reason for one: the far ends of the storms place no call.</summary>
        public int Unanswered;

        /// <summary>
        /// Answers that were told by the event of the answer. A lost one can hide behind the next event of the call: a hold by the
        /// Bridge says that the call is active too, but the call is on hold when it becomes so.
        /// </summary>
        public int Answers;

        /// <summary>Counts the answers of a phone that has no context and no call yet: each call is followed from the notice that lists it.</summary>
        public void CountAnswers(Phone phone) => phone.PropertyChanged += (_, listed) =>
        {
            if (listed.PropertyName != nameof(Phone.Calls)) return;
            Call call = phone.Calls[^1];
            call.PropertyChanged += (_, e) =>
            {
                if (e.PropertyName == nameof(Call.State) && call is { State: CallState.Active, IsOnHold: false }) Interlocked.Increment(ref Answers);
            };
        };
    }

    /// <summary>Dials until a call is answered, and counts the calls that were not.</summary>
    private static async Task<Call> Answered(Phone phone, string target, Dials dials)
    {
        var clock = System.Diagnostics.Stopwatch.StartNew();
        while (true)
        {
            if (clock.Elapsed > Patience * 3) throw new Xunit.Sdk.XunitException("no call was answered");
            Call? call = null;
            if (Refusal(() => call = phone.StartCall(target, video: false)) is not null)
            {
                await Task.Delay(1);
                continue;
            }
            try
            {
                await call!.WaitConnectedAsync().WaitAsync(TimeSpan.FromSeconds(2));
                return call;
            }
            catch (CallFailedException)
            {
                Interlocked.Increment(ref dials.Failed);
            }
            catch (TimeoutException)
            {
                Interlocked.Increment(ref dials.Unanswered);
                call!.HangUpQuietly();
                await call.WaitEndedAsync().WaitAsync(Patience);
            }
        }
    }

    /// <summary>Every answered call had its private mode, then idle, then its end, which was the last told of it.</summary>
    private static async Task JudgeStorm(Accounts accounts, ICollection<Call> answered)
    {
        var told = answered.ToDictionary(c => c, _ => new List<string>());
        await foreach (AccountEvent e in accounts.Events)
        {
            Assert.False(e.Kind == AccountEventKind.Mode && e.Call is null, "a mode of no call");
            if (e.Call is { } call && told.TryGetValue(call, out List<string>? of)) of.Add(e.Kind == AccountEventKind.Mode ? $"{e.Mode}" : "call");
        }
        foreach ((Call call, List<string> of) in told)
        {
            Assert.True(
                of.Where(s => s != "call").First() == "Private" && of.Count(s => s == "Idle") == 1 && of.TakeLast(2).SequenceEqual(new[] { "Idle", "call" }),
                $"call {call.Id} of {call.Account!.User}: {string.Join(" ", of)}");
        }
    }

    [Fact]
    public async Task Redials_right_after_each_hang_up_lose_no_mode_and_no_end()
    {
        await using var rig = new RealRig();
        await rig.FarEnd("8712");
        Phone phone = await Task.Run(() => rig.Accounts.Add(RealRig.User("8711")));
        await phone.Settled.WaitAsync(Patience);
        var answered = new List<Call>();
        var dials = new Dials();
        for (int round = 0; round < Rounds(40); round++)
        {
            Call call = await Answered(phone, "8712", dials);
            answered.Add(call);
            await WaitFor(() => call.Mode == LegMode.Private, $"the mode of call {call.Id} in round {round}");
            call.HangUp();
        }
        await rig.Accounts.StopAsync().WaitAsync(Patience);
        Console.WriteLine($"STORM redial answered={answered.Count} failed={dials.Failed} unanswered={dials.Unanswered}");
        await JudgeStorm(rig.Accounts, answered);
        Assert.Equal(0, dials.Unanswered);
    }

    [Fact]
    public async Task Phones_that_come_and_go_and_get_each_others_handles_mix_up_no_mode()
    {
        await using var rig = new RealRig();
        var handles = new ConcurrentQueue<nint>();
        var answered = new ConcurrentBag<Call>();
        var dials = new Dials();
        async Task Worker(string user, string target)
        {
            for (int round = 0; round < Rounds(15); round++)
            {
                Phone phone = rig.Accounts.Add(RealRig.User(user));
                dials.CountAnswers(phone);
                handles.Enqueue(KeyOf(phone));
                await phone.Settled.WaitAsync(Patience);
                Call call = await Answered(phone, target, dials);
                await WaitFor(() => call.Mode != LegMode.Idle, $"the mode of {user}'s call in round {round}");
                answered.Add(call);
                await rig.Accounts.RemoveAsync(RealRig.User(user)).WaitAsync(Patience);
                Assert.Equal((CallState.Ended, LegMode.Idle), (call.State, call.Mode));
                Assert.Equal(PhoneError.NoSuchCall, Refusal(() => rig.Accounts.Focus(call)));
            }
        }
        await rig.FarEnd("8722");
        await rig.FarEnd("8724");
        await rig.FarEnd("8726");
        await Task.WhenAll(Task.Run(() => Worker("8721", "8722")), Task.Run(() => Worker("8723", "8724")), Task.Run(() => Worker("8725", "8726")));
        await rig.Accounts.StopAsync().WaitAsync(Patience);
        Console.WriteLine($"STORM handles phones={handles.Count} reused={handles.Count - handles.Distinct().Count()} answers={dials.Answers} failed={dials.Failed} unanswered={dials.Unanswered}");
        await JudgeStorm(rig.Accounts, answered.ToList());
        Assert.Equal((0, answered.Count), (dials.Unanswered, dials.Answers));
    }
}
