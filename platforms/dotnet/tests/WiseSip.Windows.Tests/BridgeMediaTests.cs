using System.Reflection;
using WiseSip.Internal;
using WiseSip.Tests;
using WiseSip.Windows;
using Xunit;

namespace WiseSip.Windows.Tests;

public sealed class BridgeMediaTests
{
    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(10);
    private static readonly Account Alice = new("2001", "pw", "pbx.test");
    private static readonly Account Bob = new("2003", "pw", "pbx.test");

    private sealed class FakeAudio : IAudioDriver
    {
        private readonly object _gate = new();
        public int Starts;
        public int Stops;
        public bool DenyMicrophone;
        public readonly List<bool> Microphones = new();
        public readonly List<(int Count, int Rate)> Played = new();
        public int Closing; // the closes that have begun
        public Action? Closed;
        public Task Opening = Task.CompletedTask;
        private bool _running;

        public Task StartAsync(bool microphone, CancellationToken cancellationToken = default)
        {
            Interlocked.Increment(ref Starts);
            lock (_gate) Microphones.Add(microphone);
            if (microphone && DenyMicrophone) throw new MicrophoneAccessDeniedException();
            lock (_gate) _running = true;
            return Opening;
        }

        public void Stop()
        {
            Interlocked.Increment(ref Closing);
            Closed?.Invoke();
            Interlocked.Increment(ref Stops);
            lock (_gate) _running = false;
        }

        // As the real driver: dropped while the speaker does not run.
        public void Play(ReadOnlyMemory<short> samples, int sampleRate)
        {
            lock (_gate)
            {
                if (_running) Played.Add((samples.Length, sampleRate));
            }
        }

        public int PlayedCount
        {
            get { lock (_gate) return Played.Count; }
        }
    }

    private sealed class Rig : IAsyncDisposable
    {
        public readonly FakeBridge Bridge = new();
        public readonly FakeCore AliceCore = new() { Key = 101 };
        public readonly FakeCore BobCore = new() { Key = 102 };
        public readonly FakeAudio Audio = new();
        public readonly Accounts Accounts;
        public readonly BridgeMedia Media;

        public Rig(bool denyMicrophone = false, MediaOptions media = MediaOptions.Automatic)
        {
            Audio.DenyMicrophone = denyMicrophone;
            Accounts = new Accounts(Bridge, (account, _) => account.User == "2001" ? AliceCore : BobCore, MediaOptions.Custom);
            Accounts.Add(Alice);
            Accounts.Add(Bob);
            Media = new BridgeMedia(Audio, Accounts, media);
        }

        public ValueTask DisposeAsync() => Accounts.DisposeAsync();
    }

    private static async Task Until(Func<bool> condition, string what)
    {
        if (!await InTime(condition)) throw new Xunit.Sdk.XunitException($"timed out after {Patience.TotalSeconds:0} s waiting for: {what}");
    }

    /// <summary>
    /// Whether it comes true. It holds no thread of the pool meanwhile: on a machine with few processors what is waited for may need
    /// that thread, and a new one takes the pool about a second.
    /// </summary>
    private static async Task<bool> InTime(Func<bool> condition)
    {
        var limit = System.Diagnostics.Stopwatch.StartNew();
        while (!condition())
        {
            if (limit.Elapsed > Patience) return false;
            await Task.Delay(10);
        }
        return true;
    }

    private static void Activate(FakeCore core, ulong id) =>
        core.SendCall(CoreChange.Answered, FakeCore.Answered(FakeCore.Outgoing(id)));

    private static void End(FakeCore core, ulong id) =>
        core.SendCall(CoreChange.Ended, FakeCore.Ended(FakeCore.Answered(FakeCore.Outgoing(id)), CallEndKind.LocalHangup));

    [Fact]
    public async Task One_driver_starts_with_the_first_active_call_of_either_account_and_stops_once_with_the_last()
    {
        await using var rig = new Rig();
        Assert.Equal(0, rig.Audio.Starts);

        Activate(rig.AliceCore, 1);
        await Until(() => rig.Audio.Starts == 1, "the driver starts with the first active call");
        Activate(rig.BobCore, 1);
        await Until(() => rig.Accounts.Phones.All(p => p.ActiveCall is { State: CallState.Active }), "both calls are active");
        await rig.Media.IdleAsync();
        Assert.Equal((1, 0), (rig.Audio.Starts, rig.Audio.Stops));
        Assert.Equal(new[] { true }, rig.Audio.Microphones);

        End(rig.AliceCore, 1);
        await Until(() => rig.Accounts.Phones[0].Calls.All(c => c.State == CallState.Ended), "the first call ended");
        await Task.Delay(300); // a wrong stop would have happened by now (the other call is still active)
        await rig.Media.IdleAsync();
        Assert.Equal((1, 0), (rig.Audio.Starts, rig.Audio.Stops));

        End(rig.BobCore, 1);
        await Until(() => rig.Audio.Stops == 1, "the driver stops with the last call");
        await rig.Media.IdleAsync();
        Assert.Equal((1, 1), (rig.Audio.Starts, rig.Audio.Stops));
    }

    [Fact]
    public async Task The_microphone_goes_to_the_Bridge_and_the_Bridges_audio_goes_to_the_speaker_and_the_Accounts_speaker_is_taken_by_the_driver_only()
    {
        await using var rig = new Rig();
        Activate(rig.AliceCore, 1);
        await Until(() => rig.Audio.Starts == 1, "the driver starts");

        // What the driver's capture callback does (WindowsAccounts wires it so).
        rig.Media.OnMicrophone(new short[480], 48000, 1);
        Assert.Contains("push_audio:480:48000:1", rig.Bridge.Commands);

        rig.Bridge.SendAudio(new short[160], 8000);
        await Until(() => rig.Audio.PlayedCount == 1, "the Bridge's audio reaches the speaker");
        Assert.Equal((160, 8000), rig.Audio.Played.Single());
    }

    [Fact]
    public async Task A_denied_microphone_leaves_the_speaker_running()
    {
        await using var rig = new Rig(denyMicrophone: true);
        Activate(rig.AliceCore, 1);
        await Until(() => rig.Audio.Starts == 2, "the driver starts again without the microphone");
        await rig.Media.IdleAsync();
        Assert.Equal(new[] { true, false }, rig.Audio.Microphones);

        rig.Bridge.SendAudio(new short[160], 8000);
        await Until(() => rig.Audio.PlayedCount == 1, "the speaker plays");
        Assert.Equal(0, rig.Audio.Stops);
    }

    private static object? Subscribers(Phone phone) =>
        typeof(Phone).GetField("PropertyChanged", BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(phone);

    [Fact]
    public async Task A_phone_added_after_the_media_starts_the_driver_on_its_first_active_call_without_waiting_for_a_scan()
    {
        // The old scan ran every 100 ms, so a late phone's call was seen after 0 to 100 ms; with no timer it is seen at once.
        for (int round = -1; round < 6; round++) // round -1 warms the code up and is not judged
        {
            var bridge = new FakeBridge();
            var late = new FakeCore { Key = 103 };
            var audio = new FakeAudio();
            await using var accounts = new Accounts(bridge, (_, _) => late, MediaOptions.Custom);
            var media = new BridgeMedia(audio, accounts);
            accounts.Add(Alice);

            var clock = System.Diagnostics.Stopwatch.StartNew();
            Activate(late, 1);
            await Until(() => audio.Starts == 1, "the driver starts with the late phone's first active call");
            Assert.True(round < 0 || clock.ElapsedMilliseconds < 80, $"round {round}: the driver took {clock.ElapsedMilliseconds} ms to start");
        }
    }

    [Fact]
    public async Task A_removed_phone_and_an_ended_call_hold_no_subscription_of_the_media()
    {
        await using var rig = new Rig();
        Phone bob = rig.Accounts.Phones[1];
        Activate(rig.BobCore, 1);
        await Until(() => rig.Audio.Starts == 1, "the driver starts");
        Call call = bob.Calls.Single();
        End(rig.BobCore, 1);
        await Until(() => call.State == CallState.Ended, "the call ends");
        Assert.Null(call.PropertyChangedHandler);

        await rig.Accounts.RemoveAsync(Bob);
        Assert.Null(Subscribers(bob));
        Assert.Null(Subscribers(rig.Accounts.Phones[0]));
        await Until(() => rig.Audio.Stops == 1, "the driver stops with the last call");
    }

    // ---- R14: video -------------------------------------------------------------------------------

    private sealed class FakeCamera : ICameraDriver
    {
        public int Starts;
        public int Stops;
        public int Closing; // the closes that have begun
        public Action? Closed;
        public Task Opening = Task.CompletedTask;

        public Task StartAsync(CancellationToken cancellationToken = default)
        {
            Interlocked.Increment(ref Starts);
            return Opening;
        }

        public void Stop()
        {
            Interlocked.Increment(ref Closing);
            Closed?.Invoke();
            Interlocked.Increment(ref Stops);
        }
    }

    /// <summary>A core that takes the app's media: it records the pictures, or refuses them.</summary>
    private sealed class VideoCore(nint key) : ICoreBridge, IMediaCore, IPhoneKey
    {
        private readonly List<string> _pictures = new();
        public readonly FakeCore Inner = new() { Key = key };
        public volatile bool Refusing;
        public Action? OnPicture;
        public Action? OnSound;
        public int Sounds;
        public IReadOnlyList<string> Pictures { get { lock (_pictures) return _pictures.ToArray(); } }
        public nint Key => key;
        public MediaHub Media { get; } = new();
        public System.Threading.Channels.ChannelReader<CoreInput> Queue => Inner.Queue;
        public bool Post(CoreInput input) => Inner.Post(input);
        public ulong Dial(string target, bool video) => Inner.Dial(target, video);
        public void Answer(ulong call, bool video) => Inner.Answer(call, video);
        public void Decline(ulong call) => Inner.Decline(call);
        public void HangUp(ulong call) => Inner.HangUp(call);
        public void Hold(ulong call) => Inner.Hold(call);
        public void Resume(ulong call) => Inner.Resume(call);
        public void SendDtmf(ulong call, string digits) => Inner.SendDtmf(call, digits);
        public CallStats GetStats(ulong call) => Inner.GetStats(call);
        public void SetMuted(bool muted) => Inner.SetMuted(muted);
        public void SetCameraEnabled(bool enabled) => Inner.SetCameraEnabled(enabled);
        public void SetInputs(int audio, int video) => Inner.SetInputs(audio, video);
        public void SetIceServers(IReadOnlyList<IceServer> servers) => Inner.SetIceServers(servers);
        public void NetworkChanged() => Inner.NetworkChanged();
        public Task StopAsync() => Inner.StopAsync();
        public void PushAudio(ReadOnlySpan<short> samples, int sampleRate, int channels)
        {
            OnSound?.Invoke();
            Interlocked.Increment(ref Sounds);
        }

        public void PushVideo(PixelFormat format, int width, int height, int rotation,
            ReadOnlySpan<byte> plane0, int stride0, ReadOnlySpan<byte> plane1, int stride1, ReadOnlySpan<byte> plane2, int stride2)
        {
            OnPicture?.Invoke();
            lock (_pictures) _pictures.Add($"{format}:{width}x{height}:{rotation}:{plane0.Length}/{stride0}:{plane1.Length}/{stride1}:{plane2.Length}/{stride2}");
            if (Refusing) throw new PhoneException(PhoneError.WrongState, "this phone takes no picture");
        }
    }

    private sealed class VideoRig : IAsyncDisposable
    {
        public readonly VideoCore Alice = new(101);
        public readonly VideoCore Bob = new(102);
        public readonly FakeAudio Audio = new();
        public readonly FakeCamera Camera = new();
        public readonly FakeBridge Bridge = new();
        public readonly Accounts Accounts;
        public readonly BridgeMedia Media;

        public VideoRig(MediaOptions media)
        {
            // As WindowsAccounts.Create: the devices are the package's, so the Core is told Custom.
            Accounts = new Accounts(Bridge, (account, _) => account.User == "2001" ? Alice : Bob,
                media == MediaOptions.Synthetic ? MediaOptions.Synthetic : MediaOptions.Custom);
            Accounts.Add(BridgeMediaTests.Alice);
            Accounts.Add(BridgeMediaTests.Bob);
            Media = new BridgeMedia(Audio, Accounts, media, Camera);
        }

        /// <summary>One picture of the camera, as its driver gives it.</summary>
        public void Picture() => Media.OnPicture(PixelFormat.Nv12, 16, 16, new byte[256], 16, new byte[128], 16, 90);

        public (int Alice, int Bob) Fed => (Alice.Pictures.Count, Bob.Pictures.Count);

        public async Task Tell(VideoCore core, CoreChange change, CallSnapshot call)
        {
            core.Inner.SendCall(change, call);
            Phone phone = Accounts.Phones.Single(p => p.Core == core);
            await Until(() => phone.Calls.Any(c => c.Id == call.Id && c.State == call.State && c.HasVideo == call.Video), $"call {call.Id} is {call.State}");
            await Task.Delay(100); // the media hears of it right after
            await Media.IdleAsync();
        }

        public ValueTask DisposeAsync()
        {
            Bridge.Accept("stop"); // a refusal here would hide why the test failed
            return Accounts.DisposeAsync();
        }
    }

    private static CallSnapshot Live(ulong id, bool video = true) => FakeCore.Answered(FakeCore.Outgoing(id), video);

    private static CallSnapshot Over(ulong id) => FakeCore.Ended(Live(id), CallEndKind.LocalHangup);

    [Fact]
    public async Task R14_one_camera_starts_with_the_first_call_with_video_feeds_every_such_call_of_both_accounts_and_stops_with_the_last()
    {
        await using var rig = new VideoRig(MediaOptions.Automatic);
        await rig.Tell(rig.Alice, CoreChange.Answered, Live(1, video: false));
        Assert.Equal((0, 0), (rig.Camera.Starts, rig.Camera.Stops)); // an audio call

        await rig.Tell(rig.Bob, CoreChange.Answered, Live(1));
        Assert.Equal((1, 0), (rig.Camera.Starts, rig.Camera.Stops));
        rig.Picture();
        Assert.Equal((0, 1), rig.Fed); // the audio call gets none
        Assert.Equal("Nv12:16x16:90:256/16:128/16:0/0", rig.Bob.Pictures[0]);

        await rig.Tell(rig.Alice, CoreChange.Ended, Over(1) with { Video = false });
        await rig.Tell(rig.Alice, CoreChange.Answered, Live(2));
        rig.Picture();
        Assert.Equal((1, 2), rig.Fed);
        rig.Alice.Refusing = true; // the first phone's refusal does not keep the picture from the other
        rig.Picture();
        Assert.Equal((2, 3), rig.Fed);
        rig.Alice.Refusing = false;
        rig.Accounts.Phones[0].IsCameraEnabled = false;
        rig.Picture();
        Assert.Equal((2, 4), rig.Fed);
        rig.Accounts.Phones[0].IsCameraEnabled = true;

        await rig.Tell(rig.Bob, CoreChange.Ended, Over(1));
        Assert.Equal((1, 0), (rig.Camera.Starts, rig.Camera.Stops));
        rig.Picture();
        Assert.Equal((3, 4), rig.Fed);
        await rig.Tell(rig.Alice, CoreChange.Ended, Over(2));
        Assert.Equal((1, 1), (rig.Camera.Starts, rig.Camera.Stops));
        rig.Picture();
        Assert.Equal((3, 4), rig.Fed);
    }

    [Fact]
    public async Task R14_the_camera_runs_exactly_while_a_phone_with_its_camera_on_has_an_active_call_with_video()
    {
        await using var rig = new VideoRig(MediaOptions.Automatic);
        Phone alice = rig.Accounts.Phones[0], bob = rig.Accounts.Phones[1];
        async Task Expect(int starts, int stops, string when)
        {
            await rig.Media.IdleAsync();
            Assert.True((starts, stops) == (rig.Camera.Starts, rig.Camera.Stops), $"{when}: {rig.Camera.Starts} starts and {rig.Camera.Stops} stops, not {starts} and {stops}");
        }
        alice.IsCameraEnabled = false;
        await rig.Tell(rig.Alice, CoreChange.Answered, Live(1));
        await Expect(0, 0, "Alice's call, her camera off");
        bob.IsCameraEnabled = false;
        bob.IsCameraEnabled = true;
        await Expect(0, 0, "Bob's camera on, with no call");
        await rig.Tell(rig.Bob, CoreChange.Answered, Live(1));
        await Expect(1, 0, "Bob's call, his camera on");

        alice.IsCameraEnabled = true;
        await Expect(1, 0, "both on");
        bob.IsCameraEnabled = false;
        await Expect(1, 0, "Bob's off, Alice's on");
        alice.IsCameraEnabled = false;
        await Expect(1, 1, "the last one off");
        rig.Picture();
        Assert.Equal((0, 0), rig.Fed);

        bob.IsCameraEnabled = true;
        await Expect(2, 1, "Bob's on again");
        rig.Picture();
        Assert.Equal((0, 1), rig.Fed);
        await rig.Tell(rig.Bob, CoreChange.Ended, Over(1));
        await Expect(2, 2, "Bob's call over, Alice's camera off");
        alice.IsCameraEnabled = true;
        await Expect(3, 2, "Alice's on again");
        rig.Alice.Inner.Refuse("camera", PhoneError.Stopped);
        Assert.Throws<PhoneException>(() => alice.IsCameraEnabled = false);
        await Expect(3, 2, "a refused switch");
        await rig.Tell(rig.Alice, CoreChange.Ended, Over(1));
        await Expect(3, 3, "no call");
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task R14_a_call_with_video_that_is_not_active_starts_no_camera_and_gets_no_picture(bool incoming)
    {
        await using var rig = new VideoRig(MediaOptions.Automatic);
        CallSnapshot ringing = incoming ? FakeCore.Incoming(1) : FakeCore.Outgoing(1) with { State = CallState.Ringing };
        await rig.Tell(rig.Bob, CoreChange.Created, ringing);
        Assert.Equal((0, 0), (rig.Camera.Starts, rig.Camera.Stops));

        await rig.Tell(rig.Alice, CoreChange.Answered, Live(1));
        rig.Picture();
        Assert.Equal((1, 0), rig.Fed);
        await rig.Tell(rig.Alice, CoreChange.Ended, Over(1));
        Assert.Equal((1, 1), (rig.Camera.Starts, rig.Camera.Stops)); // Bob's call still rings
        await rig.Tell(rig.Bob, CoreChange.Answered, ringing with { State = CallState.Active, Answered = true });
        rig.Picture();
        Assert.Equal((2, 1, (1, 1)), (rig.Camera.Starts, rig.Camera.Stops, rig.Fed));
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task R14_the_camera_stops_with_the_accounts_and_with_the_media(bool accounts)
    {
        await using var rig = new VideoRig(MediaOptions.Automatic);
        await rig.Tell(rig.Alice, CoreChange.Answered, Live(1));
        Assert.Equal(1, rig.Camera.Starts);

        if (accounts) await rig.Accounts.StopAsync().WaitAsync(Patience);
        else rig.Media.StopAll();

        await Until(() => rig.Camera.Stops == 1, "the camera stops");
        rig.Picture();
        Assert.Equal((0, 0), rig.Fed);
        Assert.Equal(1, rig.Camera.Starts);
    }

    [Theory]
    [InlineData(MediaOptions.Synthetic, "inputs:1:1")]
    [InlineData(MediaOptions.Custom, "inputs:0:0")]
    [InlineData(MediaOptions.Automatic, "inputs:0:0")]
    public async Task R14_the_inputs_are_set_once_per_phone_and_only_automatic_has_a_camera(MediaOptions media, string inputs)
    {
        await using var rig = new VideoRig(media);
        foreach (VideoCore core in new[] { rig.Alice, rig.Bob })
        {
            for (ulong id = 1; id <= 2; id++)
            {
                await rig.Tell(core, CoreChange.Answered, Live(id));
                rig.Picture();
                await rig.Tell(core, CoreChange.Ended, Over(id));
            }
            Assert.Equal(inputs, Assert.Single(core.Inner.Commands, c => c.StartsWith("inputs", StringComparison.Ordinal)));
        }

        bool camera = media == MediaOptions.Automatic;
        Assert.Equal(camera ? (4, 4) : (0, 0), (rig.Camera.Starts, rig.Camera.Stops));
        Assert.Equal(camera ? (2, 2) : (0, 0), rig.Fed);
    }

    [Fact]
    public async Task R14_a_change_of_a_call_that_races_StopAll_does_not_start_the_devices_again()
    {
        for (int round = 0; round < 40; round++)
        {
            await using var rig = new VideoRig(MediaOptions.Automatic);
            for (ulong id = 1; id <= 300; id++) rig.Alice.Inner.SendCall(CoreChange.Ended, Over(id)); // they make each look at the calls take longer
            await rig.Tell(rig.Alice, CoreChange.Answered, Live(301));
            var refresh = (Action)typeof(Accounts).GetField("CallsChanged", BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(rig.Accounts)!;
            using var looking = new CountdownEvent(3);
            bool over = false;
            Task[] changes = Enumerable.Range(0, 3).Select(_ => Task.Run(() =>
            {
                looking.Signal();
                while (!Volatile.Read(ref over)) refresh();
            })).ToArray();
            Assert.True(looking.Wait(Patience));
            Thread.SpinWait(round * 50);

            rig.Media.StopAll();
            Volatile.Write(ref over, true);
            await Task.WhenAll(changes).WaitAsync(Patience);
            await rig.Media.IdleAsync();

            Assert.Equal((1, 1), (rig.Camera.Starts, rig.Camera.Stops));
        }
    }

    // ---- R17: the devices follow at once ------------------------------------------------------------

    /// <summary>The devices go on capturing, as real ones do until they are closed, and what the media tells of a failure is kept.</summary>
    private sealed class Capturing : IDisposable
    {
        private volatile bool _over;
        private readonly Thread _thread;
        public readonly System.Collections.Concurrent.ConcurrentQueue<string> Failures = new();

        public Capturing(VideoRig rig)
        {
            rig.Media.DeviceFailed += (device, why) => Failures.Enqueue($"{device}: {why.Message}");
            _thread = new Thread(() =>
            {
                while (!_over)
                {
                    rig.Media.OnMicrophone(new short[160], 8000, 1);
                    rig.Picture();
                    Thread.Yield();
                }
            }) { IsBackground = true };
            _thread.Start();
        }

        public void Dispose()
        {
            _over = true;
            _thread.Join();
        }
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task R17_a_stop_begins_to_close_every_device_before_it_asks_a_phone_waits_for_none_and_tells_no_failure(bool removalRunning)
    {
        await using var rig = new VideoRig(MediaOptions.Automatic);
        await rig.Tell(rig.Alice, CoreChange.Answered, Live(1));
        await rig.Tell(rig.Bob, CoreChange.Answered, Live(1));
        Assert.Equal((1, 1), (rig.Audio.Starts, rig.Camera.Starts));
        using var held = new Hold();
        using var closing = new Hold();
        rig.Alice.Inner.StopHeld = rig.Bob.Inner.StopHeld = held.Task;
        rig.Audio.Closed = rig.Camera.Closed = closing.Task.Wait; // neither keeps the other from beginning
        var begun = new System.Collections.Concurrent.ConcurrentQueue<bool>();
        // Nothing is asked until this returns: the closes have begun without any phone, or they do not begin.
        void Asked() => begun.Enqueue(SpinWait.SpinUntil(() => (rig.Audio.Closing, rig.Camera.Closing) == (1, 1), TimeSpan.FromSeconds(2)));
        using var capturing = new Capturing(rig);
        Task removal = Task.CompletedTask;
        if (removalRunning)
        {
            removal = rig.Accounts.RemoveAsync(Bob);
            await Until(() => rig.Accounts.Phones.Count == 1, "the removal has begun");
            await Task.Delay(100);
        }
        rig.Alice.Inner.OnStopAsked = Asked;
        if (!removalRunning) rig.Bob.Inner.OnStopAsked = Asked;

        Task stop = rig.Accounts.StopAsync();
        await Until(() => begun.Count == (removalRunning ? 1 : 2), "every phone is asked");
        (bool over, CallState state, int closed) = (stop.IsCompleted, rig.Accounts.Phones[0].Calls.Single().State, rig.Audio.Stops + rig.Camera.Stops);
        int fed = rig.Fed.Alice + rig.Fed.Bob;
        await Task.Delay(100);
        int fedAfter = rig.Fed.Alice + rig.Fed.Bob;
        held.Release();
        await stop.WaitAsync(Patience);
        await removal.WaitAsync(Patience);
        int closedAtTheEnd = rig.Audio.Stops + rig.Camera.Stops;
        closing.Release();
        await rig.Media.IdleAsync().WaitAsync(Patience);

        Assert.DoesNotContain(false, begun);
        Assert.Equal((false, CallState.Active, 0, 0), (over, state, closed, closedAtTheEnd)); // the stop waited for the phones, not for the devices
        Assert.Equal(fed, fedAfter);
        Assert.Empty(capturing.Failures);
        Assert.Equal((1, 1, 1, 1), (rig.Audio.Starts, rig.Audio.Stops, rig.Camera.Starts, rig.Camera.Stops));
    }

    [Theory]
    [InlineData("none", true, true)]
    [InlineData("audio", false, true)]
    [InlineData("video", false, false)]
    public async Task R17_a_removal_begins_to_close_the_devices_that_no_other_call_needs_before_it_asks_its_phone(string other, bool closesMicrophone, bool closesCamera)
    {
        await using var rig = new VideoRig(MediaOptions.Automatic);
        await rig.Tell(rig.Alice, CoreChange.Answered, Live(1));
        if (other != "none") await rig.Tell(rig.Bob, CoreChange.Answered, Live(1, video: other == "video"));
        Phone alice = rig.Accounts.Phones[0];
        (int, int) expected = (closesMicrophone ? 1 : 0, closesCamera ? 1 : 0);
        using var held = new Hold();
        using var closing = new Hold();
        rig.Alice.Inner.StopHeld = held.Task;
        rig.Audio.Closed = rig.Camera.Closed = closing.Task.Wait;
        var begun = new System.Collections.Concurrent.ConcurrentQueue<bool>();
        rig.Alice.Inner.OnStopAsked = () => begun.Enqueue(SpinWait.SpinUntil(() => (rig.Audio.Closing, rig.Camera.Closing) == expected, TimeSpan.FromSeconds(2)));
        using var capturing = new Capturing(rig);

        Task removal = rig.Accounts.RemoveAsync(Alice);
        await Until(() => begun.Count == 1, "Alice's phone is asked to stop");
        (bool over, CallState state) = (removal.IsCompleted, alice.Calls.Single().State);
        await Task.Delay(50); // a picture that was on its way
        (int alices, int bobs) = rig.Fed;
        await Task.Delay(200);
        (int alicesAfter, int bobsAfter) = rig.Fed;
        (int, int) still = (rig.Audio.Closing, rig.Camera.Closing);
        held.Release();
        await removal.WaitAsync(Patience); // the devices have not closed
        int closed = rig.Audio.Stops + rig.Camera.Stops;
        closing.Release();
        await rig.Media.IdleAsync().WaitAsync(Patience);

        Assert.DoesNotContain(false, begun);
        Assert.Equal((false, CallState.Active, 0), (over, state, closed));
        Assert.Equal(expected, still);
        Assert.Equal(alices, alicesAfter);
        Assert.Equal(other == "video", bobsAfter > bobs);
        Assert.Empty(capturing.Failures);
        Assert.Equal((1, 1), (rig.Audio.Starts, rig.Camera.Starts));
        Assert.Equal(expected, (rig.Audio.Stops, rig.Camera.Stops));
    }

    /// <summary>The close of one device goes wrong; the other device is well.</summary>
    private static void Break(VideoRig rig, string device, string fault, Hold release)
    {
        Action closed = fault switch
        {
            "hangs" => release.Task.Wait,
            "is slow" => () => release.Task.Wait(1500),
            _ => () => throw new InvalidOperationException("it does not close"),
        };
        if (device == "audio") rig.Audio.Closed = closed;
        else rig.Camera.Closed = closed;
    }

    private static int Pushes(VideoRig rig) => rig.Bridge.Commands.Count(c => c.StartsWith("push_audio", StringComparison.Ordinal));

    /// <summary>What is taken now from the devices: one buffer and one picture, as a driver gives them.</summary>
    private static (int Buffers, int Pictures) Taken(VideoRig rig)
    {
        (int pushes, int pictures) = (Pushes(rig), rig.Fed.Alice + rig.Fed.Bob);
        rig.Media.OnMicrophone(new short[160], 8000, 1);
        rig.Picture();
        return (Pushes(rig) - pushes, rig.Fed.Alice + rig.Fed.Bob - pictures);
    }

    public static IEnumerable<object[]> Faults(params string[] how) =>
        from h in how from device in new[] { "audio", "camera" } from fault in new[] { "hangs", "is slow", "throws" } select new object[] { h, device, fault };

    [Theory]
    [MemberData(nameof(Faults), new object[] { new[] { "stop", "remove", "a phone's stop", "a stop that is tried again" } })]
    public async Task R17_a_device_that_does_not_close_keeps_no_phone_from_being_asked_and_no_stop_from_ending(string how, string device, string fault)
    {
        await using var rig = new VideoRig(MediaOptions.Automatic);
        using var release = new Hold();
        await rig.Tell(rig.Alice, CoreChange.Answered, Live(1));
        Assert.Equal((1, 1), Taken(rig));
        Phone alice = rig.Accounts.Phones[0], bob = rig.Accounts.Phones[1];
        var failed = new System.Collections.Concurrent.ConcurrentQueue<string>();
        rig.Media.DeviceFailed += (which, _) => failed.Enqueue(which);
        Break(rig, device, fault, release);
        int asked = 0, all = how is "stop" or "a stop that is tried again" ? 2 : 1; // no event: the rig's dispose may ask too
        rig.Alice.Inner.OnStopAsked = () =>
        {
            rig.Alice.Inner.SendCall(CoreChange.Ended, Over(1)); // as the Core, on its way to the stop
            Interlocked.Increment(ref asked);
        };
        if (all == 2) rig.Bob.Inner.OnStopAsked = () => Interlocked.Increment(ref asked);
        if (how == "a stop that is tried again") rig.Bridge.Refuse("stop", PhoneError.Busy);

        Task stop = how switch { "remove" => rig.Accounts.RemoveAsync(Alice), "a phone's stop" => alice.StopAsync(), _ => rig.Accounts.StopAsync() };
        if (how != "a phone's stop") Assert.Equal((0, 0), Taken(rig)); // at once: whatever the devices still do
        Assert.True(await Task.Run(() => SpinWait.SpinUntil(() => Volatile.Read(ref asked) == all, TimeSpan.FromSeconds(1))), "a phone was not asked within 1 s");
        Task ended = await Task.WhenAny(stop, Task.Delay(TimeSpan.FromSeconds(1)));
        Assert.True(ended == stop, "the stop waits for the device");
        if (how == "a stop that is tried again")
        {
            Assert.Equal(PhoneError.Busy, (await Assert.ThrowsAsync<PhoneException>(() => stop)).Error);
            rig.Bridge.Accept("stop");
            await rig.Accounts.StopAsync().WaitAsync(TimeSpan.FromSeconds(1));
        }
        await stop.ContinueWith(_ => { }, TaskScheduler.Default);
        await Until(() => alice.Calls.Single().State == CallState.Ended, "the end is told");
        await Until(() => (rig.Audio.Closing, rig.Camera.Closing) == (1, 1), "both devices begin to close");
        await Until(() => (device == "audio" ? rig.Camera.Stops : rig.Audio.Stops) == 1, "the other device has closed");
        Assert.Equal((0, 0), Taken(rig));
        if (how is "remove" or "a phone's stop") await bob.StopAsync().WaitAsync(TimeSpan.FromSeconds(1)); // another phone
        release.Release();
        await rig.Media.IdleAsync().WaitAsync(Patience);

        Assert.Equal(fault == "throws" ? new[] { device } : Array.Empty<string>(), failed);
        Assert.Equal((1, 1, 1, 1), (rig.Audio.Starts, rig.Audio.Closing, rig.Camera.Starts, rig.Camera.Closing)); // and it is not tried again
    }

    [Theory]
    [MemberData(nameof(Faults), new object[] { new[] { "then a phone stops", "then an account is removed", "then all stop" } })]
    public async Task R17_a_device_that_does_not_close_after_a_hang_up_holds_up_neither_that_phone_nor_another(string then, string device, string fault)
    {
        await using var rig = new VideoRig(MediaOptions.Automatic);
        using var release = new Hold();
        await rig.Tell(rig.Alice, CoreChange.Answered, Live(1));
        Phone alice = rig.Accounts.Phones[0], bob = rig.Accounts.Phones[1];
        Break(rig, device, fault, release);

        alice.Calls.Single().HangUp();
        rig.Alice.Inner.SendCall(CoreChange.Ended, Over(1));
        await Until(() => (rig.Audio.Closing, rig.Camera.Closing) == (1, 1), "both devices begin to close");
        rig.Alice.Inner.SendCall(CoreChange.Created, FakeCore.Incoming(2)); // Alice's loop goes on
        Assert.True(await Task.Run(() => SpinWait.SpinUntil(() => alice.IncomingCall is not null, TimeSpan.FromSeconds(1))), "the phone's loop waits for the device");
        rig.Bob.Inner.SendCall(CoreChange.Answered, Live(1));
        Assert.True(await Task.Run(() => SpinWait.SpinUntil(() => bob.ActiveCall is { State: CallState.Active }, TimeSpan.FromSeconds(1))), "another phone's loop waits for the device");

        Task stop = then switch { "then a phone stops" => bob.StopAsync(), "then an account is removed" => rig.Accounts.RemoveAsync(Bob), _ => rig.Accounts.StopAsync() };
        await stop.WaitAsync(TimeSpan.FromSeconds(1));
        Assert.Contains("stop", rig.Bob.Inner.Commands);
    }

    [Theory]
    [MemberData(nameof(Faults), new object[] { new[] { "hang-up", "remove" } })]
    public async Task R17_a_device_starts_again_only_when_it_has_closed_and_until_then_nothing_is_taken_from_it(string how, string device, string fault)
    {
        await using var rig = new VideoRig(MediaOptions.Automatic);
        using var release = new Hold();
        await rig.Tell(rig.Alice, CoreChange.Answered, Live(1));
        Break(rig, device, fault, release);
        if (how == "remove") await rig.Accounts.RemoveAsync(Alice).WaitAsync(TimeSpan.FromSeconds(1));
        else rig.Alice.Inner.SendCall(CoreChange.Ended, Over(1));
        await Until(() => (rig.Audio.Closing, rig.Camera.Closing) == (1, 1), "both devices begin to close");
        (int, int) Starts() => device == "audio" ? (rig.Audio.Starts, rig.Camera.Starts) : (rig.Camera.Starts, rig.Audio.Starts);

        rig.Bob.Inner.SendCall(CoreChange.Answered, Live(1));
        await Until(() => Starts().Item2 == 2, "the device that closed starts for the next call");
        if (fault == "throws") await Until(() => Starts().Item1 == 2, "its close is over: it starts");
        else
        {
            await Task.Delay(200);
            Assert.Equal((1, 2), Starts());
            Assert.Equal(device == "audio" ? (0, 1) : (1, 0), Taken(rig)); // the hung one gives what is not for this call
        }
        release.Release();
        await Until(() => Starts() == (2, 2), "both run for the next call");
        await rig.Media.IdleAsync().WaitAsync(Patience);
        Assert.Equal((1, 1), Taken(rig));
        Assert.Equal((1, 1), (rig.Audio.Closing, rig.Camera.Closing));
    }

    /// <summary>What the next starts of the device do.</summary>
    private static void Open(VideoRig rig, string device, Task opening)
    {
        if (device == "audio") rig.Audio.Opening = opening;
        else rig.Camera.Opening = opening;
    }

    [Theory]
    [InlineData("audio")]
    [InlineData("camera")]
    public async Task R17_nothing_is_taken_from_a_device_whose_start_failed_until_a_start_succeeds(string device)
    {
        await using var rig = new VideoRig(MediaOptions.Automatic);
        var failed = new System.Collections.Concurrent.ConcurrentQueue<string>();
        rig.Media.DeviceFailed += (which, _) => failed.Enqueue(which);
        Open(rig, device, Task.FromException(new InvalidOperationException("it does not start")));
        await rig.Tell(rig.Alice, CoreChange.Answered, Live(1));

        Assert.Equal(new[] { device }, failed);
        Assert.Equal(device == "audio" ? (0, 1) : (1, 0), Taken(rig)); // its driver delivers all the same
        Open(rig, device, Task.CompletedTask);
        await rig.Tell(rig.Alice, CoreChange.Ended, Over(1));
        await rig.Tell(rig.Alice, CoreChange.Answered, Live(2));
        Assert.Equal((1, 1), Taken(rig));
        Assert.Equal((2, 2), (rig.Audio.Starts, rig.Camera.Starts));
    }

    [Theory]
    [InlineData("audio")]
    [InlineData("camera")]
    public async Task R17_after_a_start_that_hangs_later_calls_have_no_such_device_until_it_returns_then_it_closes_and_opens_again(string device)
    {
        await using var rig = new VideoRig(MediaOptions.Automatic);
        using var opening = new Hold();
        (int Starts, int Closing) Seen() => device == "audio" ? (rig.Audio.Starts, rig.Audio.Closing) : (rig.Camera.Starts, rig.Camera.Closing);
        int OtherStarts() => device == "audio" ? rig.Camera.Starts : rig.Audio.Starts;
        Open(rig, device, opening.Task);
        rig.Alice.Inner.SendCall(CoreChange.Answered, Live(1));
        await Until(() => Seen() == (1, 0) && OtherStarts() == 1, "both starts begin");
        await Task.Delay(100); // the other one has been settled
        rig.Alice.Inner.SendCall(CoreChange.Ended, Over(1));
        rig.Bob.Inner.SendCall(CoreChange.Answered, Live(1));
        await Until(() => rig.Accounts.Phones[0].Calls.Single().State == CallState.Ended && rig.Accounts.Phones[1].ActiveCall is not null, "the next call");
        rig.Bob.Inner.SendCall(CoreChange.Ended, Over(1)); // it may have begun before the first was over: one more, with none before it
        await Until(() => rig.Accounts.Phones[1].ActiveCall is null, "no call");
        await Task.Delay(100);
        int others = OtherStarts();
        rig.Bob.Inner.SendCall(CoreChange.Answered, Live(2));
        await Until(() => OtherStarts() == others + 1, "the other device starts for the later call");

        Assert.Equal((1, 0), Seen());
        Assert.Equal(device == "audio" ? (0, 1) : (1, 0), Taken(rig));
        Open(rig, device, Task.CompletedTask);
        opening.Release();
        await Until(() => Seen() == (2, 1), "it closes and opens again");
        await rig.Media.IdleAsync().WaitAsync(Patience);
        Assert.Equal((1, 1), Taken(rig));
        Assert.Equal((2, 1), Seen());
    }

    [Theory]
    [InlineData("audio")]
    [InlineData("camera")]
    public async Task R17_a_start_that_waited_for_a_hung_close_does_not_open_the_device_when_its_call_is_over(string device)
    {
        await using var rig = new VideoRig(MediaOptions.Automatic);
        using var release = new Hold();
        await rig.Tell(rig.Alice, CoreChange.Answered, Live(1));
        Break(rig, device, "hangs", release);
        rig.Alice.Inner.SendCall(CoreChange.Ended, Over(1));
        await Until(() => (rig.Audio.Closing, rig.Camera.Closing) == (1, 1), "both devices begin to close");
        Phone bob = rig.Accounts.Phones[1];
        for (ulong id = 1; id <= 3; id++)
        {
            rig.Bob.Inner.SendCall(CoreChange.Answered, Live(id));
            rig.Bob.Inner.SendCall(CoreChange.Ended, Over(id));
            await Until(() => bob.Calls.Any(c => c.Id == id && c.State == CallState.Ended), $"call {id} is over"); // the device still hangs
        }
        await Task.Delay(100);
        release.Release();
        await rig.Media.IdleAsync().WaitAsync(Patience);

        Assert.Equal((1, 1), device == "audio" ? (rig.Audio.Starts, rig.Audio.Stops) : (rig.Camera.Starts, rig.Camera.Stops));
    }

    [Theory]
    [InlineData("stop")]
    [InlineData("remove")]
    public async Task R17_a_handler_of_DeviceFailed_that_waits_for_the_stop_holds_up_no_phone(string how)
    {
        using var begun = new ManualResetEventSlim(); // before the rig, whose handler uses it
        await using var rig = new VideoRig(MediaOptions.Automatic);
        await rig.Tell(rig.Alice, CoreChange.Answered, Live(1));
        rig.Audio.Closed = rig.Camera.Closed = () => throw new InvalidOperationException("it does not close");
        Task stop = Task.CompletedTask;
        var waited = new System.Collections.Concurrent.ConcurrentQueue<(string, bool)>();
        rig.Media.DeviceFailed += (device, _) =>
        {
            begun.Wait(Patience);
            waited.Enqueue((device, stop.Wait(TimeSpan.FromSeconds(2))));
        };

        stop = how == "stop" ? rig.Accounts.StopAsync() : rig.Accounts.RemoveAsync(Alice);
        begun.Set();
        await Until(() => waited.Count == 2, "both failures are told");

        Assert.Equal(new[] { ("audio", true), ("camera", true) }, waited.Order());
        Assert.True(stop.IsCompletedSuccessfully);
    }

    [Theory]
    [InlineData("nothing", true)]
    [InlineData("the stop", false)]
    [InlineData("the removal of the only call's account", false)]
    [InlineData("the removal of one of two calls' accounts", true)]
    public async Task A_refused_microphone_is_told_unless_what_began_meanwhile_needs_it_no_more(string began, bool told)
    {
        await using var rig = new VideoRig(MediaOptions.Automatic);
        await rig.Tell(rig.Alice, CoreChange.Answered, Live(1));
        if (began.Contains("two")) await rig.Tell(rig.Bob, CoreChange.Answered, Live(1));
        var failed = new System.Collections.Concurrent.ConcurrentQueue<(string, PhoneError)>();
        rig.Media.DeviceFailed += (device, why) => failed.Enqueue((device, ((PhoneException)why).Error));
        Task stop = Task.CompletedTask;
        rig.Bridge.Refuse("push_audio", PhoneError.WrongState);
        rig.Bridge.OnPushAudio = () => // the buffer is on its way to the Core
        {
            if (began == "the stop") stop = rig.Accounts.StopAsync();
            else if (began != "nothing") stop = rig.Accounts.RemoveAsync(Alice);
        };

        rig.Media.OnMicrophone(new short[160], 8000, 1);
        await stop.WaitAsync(Patience);

        Assert.Equal(1, Pushes(rig));
        Assert.Equal(told ? new[] { ("microphone", PhoneError.WrongState) } : Array.Empty<(string, PhoneError)>(), failed);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task R17_a_picture_that_is_being_given_to_one_phone_does_not_reach_another_whose_stop_or_removal_began_meanwhile(bool remove)
    {
        await using var rig = new VideoRig(MediaOptions.Automatic);
        await rig.Tell(rig.Alice, CoreChange.Answered, Live(1));
        await rig.Tell(rig.Bob, CoreChange.Answered, Live(1));
        Task stop = Task.CompletedTask;
        rig.Alice.OnPicture = () => stop = remove ? rig.Accounts.RemoveAsync(Bob) : rig.Accounts.StopAsync();

        rig.Picture();
        await stop.WaitAsync(Patience);

        Assert.Equal((1, 0), rig.Fed);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task R17_the_devices_close_also_when_no_thread_of_the_pool_is_free(bool remove)
    {
        await using var rig = new VideoRig(MediaOptions.Automatic);
        await rig.Tell(rig.Alice, CoreChange.Answered, Live(1));
        using var release = new ManualResetEventSlim();
        // On a thread of its own, and nothing awaited: this needs no thread of the pool while it takes them all.
        (bool closed, Task stop) = await Task.Factory.StartNew(() =>
        {
            ThreadPool.GetMinThreads(out int threads, out _);
            using var blockers = new CountdownEvent(threads + 40);
            for (int n = 0; n < threads + 40; n++)
            {
                ThreadPool.QueueUserWorkItem(_ =>
                {
                    release.Wait(Patience);
                    blockers.Signal();
                });
            }
            Task stopping = remove ? rig.Accounts.RemoveAsync(Alice) : rig.Accounts.StopAsync();
            bool done = SpinWait.SpinUntil(() => (rig.Audio.Stops, rig.Camera.Stops) == (1, 1), TimeSpan.FromSeconds(2));
            release.Set();
            blockers.Wait(Patience);
            return (done, stopping);
        }, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);
        await stop.WaitAsync(Patience);

        Assert.True(closed, "the devices waited for a thread of the pool");
    }

    [Fact]
    public async Task R17_nothing_opens_the_devices_again_once_a_stop_has_begun_nor_after_the_Bridge_refused_it()
    {
        await using var rig = new VideoRig(MediaOptions.Automatic);
        using var opening = new Hold();
        rig.Camera.Opening = opening.Task;
        rig.Alice.Inner.SendCall(CoreChange.Answered, Live(1));
        await Until(() => (rig.Audio.Starts, rig.Camera.Starts) == (1, 1), "the camera is opening");
        using var held = new Hold();
        rig.Alice.Inner.StopHeld = held.Task;
        rig.Bridge.Refuse("stop", PhoneError.Busy);
        (Phone alice, Phone bob) = (rig.Accounts.Phones[0], rig.Accounts.Phones[1]);

        Task stop = rig.Accounts.StopAsync();
        await Until(() => rig.Audio.Stops == 1, "the microphone closes");
        opening.Release();
        await Until(() => rig.Camera.Stops == 1, "the camera closes once it has opened"); // its turn comes after the microphone's
        await rig.Media.IdleAsync();
        Assert.Equal((1, 1), (rig.Camera.Starts, rig.Camera.Stops));
        alice.IsCameraEnabled = false;
        alice.IsCameraEnabled = true;
        rig.Alice.Inner.SendCall(CoreChange.Resumed, Live(1));
        rig.Alice.Inner.SendCall(CoreChange.Answered, Live(2));
        await Until(() => alice.Calls.Any(c => c.Id == 2 && c.State == CallState.Active), "a late answer");
        held.Release();
        Assert.Equal(PhoneError.Busy, (await Assert.ThrowsAsync<PhoneException>(() => stop.WaitAsync(Patience))).Error);
        Assert.Equal(new[] { Alice, Bob }, rig.Accounts.List); // as documented
        Assert.Equal(new[] { alice, bob }, rig.Accounts.Phones);
        rig.Accounts.RaiseCallsChanged();
        await rig.Media.IdleAsync();
        Assert.Equal((1, 1, 1, 1), (rig.Audio.Starts, rig.Audio.Stops, rig.Camera.Starts, rig.Camera.Stops));

        rig.Bridge.Accept("stop");
        await rig.Accounts.StopAsync().WaitAsync(Patience);
        Assert.Empty(rig.Accounts.List);
        Assert.Equal((1, 1, 1, 1), (rig.Audio.Starts, rig.Audio.Stops, rig.Camera.Starts, rig.Camera.Stops));
    }

    [Fact]
    public async Task R17_devices_made_after_a_stop_has_begun_never_open()
    {
        var alice = new VideoCore(101);
        await using var accounts = new Accounts(new FakeBridge(), (_, _) => alice, MediaOptions.Custom);
        using var held = new Hold();
        alice.Inner.StopHeld = held.Task;
        Phone phone = accounts.Add(Alice);
        alice.Inner.SendCall(CoreChange.Answered, Live(1));
        await Until(() => phone.ActiveCall is { State: CallState.Active }, "the call");

        Task stop = accounts.StopAsync();
        (FakeAudio audio, FakeCamera camera) = (new(), new());
        var media = new BridgeMedia(audio, accounts, MediaOptions.Automatic, camera);
        await media.IdleAsync();
        held.Release();
        await stop.WaitAsync(Patience);
        await media.IdleAsync();

        Assert.Equal((0, 0), (audio.Starts, camera.Starts));
    }

    [Theory]
    [InlineData("stop", false)]
    [InlineData("stop", true)]
    [InlineData("remove", false)]
    [InlineData("remove", true)]
    public async Task R17_the_devices_of_WindowsAccounts_close_before_the_phone_has_stopped(string how, bool otherCall)
    {
        (VideoCore alice, VideoCore bob, FakeAudio audio, FakeCamera camera, FakeBridge bridge) = (new(101), new(102), new(), new(), new());
        Action<short[]>? microphone = null;
        Action? pictures = null;
        await using Accounts accounts = WindowsAccounts.Run(
            new Accounts(bridge, (account, _) => account.User == "2001" ? alice : bob, MediaOptions.Custom), MediaOptions.Automatic,
            (input, captured) => { microphone = samples => captured(input.Take(), samples, 8000, 1); return audio; },
            (input, captured) => { pictures = () => captured(input.Take(), PixelFormat.Nv12, 16, 16, new byte[256], 16, new byte[128], 16, 0); return camera; });
        Phone one = accounts.Add(Alice), two = accounts.Add(Bob);
        alice.Inner.SendCall(CoreChange.Answered, Live(1));
        if (otherCall) bob.Inner.SendCall(CoreChange.Answered, Live(1));
        await Until(() => (audio.Starts, camera.Starts) == (1, 1) && (!otherCall || two.ActiveCall is not null), "the devices and the calls");
        void Capture()
        {
            microphone!(new short[160]);
            pictures!();
        }
        await Task.Delay(100);
        Capture();
        Assert.Contains("push_audio:160:8000:1", bridge.Commands);
        Assert.Equal((1, otherCall ? 1 : 0), (alice.Pictures.Count, bob.Pictures.Count));
        using var held = new Hold();
        alice.Inner.StopHeld = bob.Inner.StopHeld = held.Task;

        Task stop = how == "stop" ? accounts.StopAsync() : accounts.RemoveAsync(Alice);
        int closed = how == "stop" || !otherCall ? 1 : 0;
        if (closed == 1) await Task.Run(() => SpinWait.SpinUntil(() => (audio.Stops, camera.Stops) == (1, 1), TimeSpan.FromSeconds(2)));
        else await Task.Delay(300);
        (int, int) seen = (audio.Stops, camera.Stops);
        (bool over, CallState state) = (stop.IsCompleted, one.Calls.Single().State);
        Capture(); // a last buffer and picture that were on their way
        (int, int) fed = (alice.Pictures.Count, bob.Pictures.Count);
        held.Release();
        await stop.WaitAsync(Patience);

        Assert.Equal(((closed, closed), false, CallState.Active), (seen, over, state));
        Assert.Equal((1, otherCall ? (how == "remove" ? 2 : 1) : 0), fed);
    }

    // ---- R15: pictures go only where they belong -----------------------------------------------------

    [Fact]
    public async Task R15_around_the_start_and_the_end_of_a_call_its_phone_gets_pictures_only_while_the_call_is_active_with_video_and_its_camera_on()
    {
        await using var rig = new VideoRig(MediaOptions.Automatic);
        Phone alice = rig.Accounts.Phones[0];
        await rig.Tell(rig.Bob, CoreChange.Answered, Live(1)); // the shared camera runs all the time
        async Task Expect(bool fed, string when)
        {
            (int before, int bobs) = rig.Fed;
            rig.Picture();
            Assert.True((before + (fed ? 1 : 0), bobs + 1) == rig.Fed, $"{when}: Alice's phone got {rig.Fed.Alice - before} pictures and Bob's {rig.Fed.Bob - bobs}");
            await Task.CompletedTask;
        }
        CallSnapshot dialled = FakeCore.Outgoing(1), coming = FakeCore.Incoming(2);
        await Expect(false, "no call");
        await rig.Tell(rig.Alice, CoreChange.Created, dialled);
        await Expect(false, "dialling");
        await rig.Tell(rig.Alice, CoreChange.Ringing, dialled with { State = CallState.Ringing });
        await Expect(false, "ringing out");
        await rig.Tell(rig.Alice, CoreChange.Answered, FakeCore.Answered(dialled, video: false));
        await Expect(false, "answered without video");
        await rig.Tell(rig.Alice, CoreChange.Resumed, FakeCore.Answered(dialled));
        await Expect(true, "with video");
        alice.IsCameraEnabled = false;
        await Expect(false, "the camera off");
        alice.IsCameraEnabled = true;
        await Expect(true, "the camera on");
        await rig.Tell(rig.Alice, CoreChange.Ended, FakeCore.Ended(FakeCore.Answered(dialled), CallEndKind.RemoteHangup));
        await Expect(false, "ended");
        await rig.Tell(rig.Alice, CoreChange.Created, coming);
        await Expect(false, "the next call rings");
        await rig.Tell(rig.Alice, CoreChange.Answered, FakeCore.Answered(coming));
        await Expect(true, "the next call is answered");
        await rig.Tell(rig.Alice, CoreChange.Ended, FakeCore.Ended(FakeCore.Answered(coming), CallEndKind.LocalHangup));
        await Expect(false, "the next call has ended");
        Assert.Equal((1, 0), (rig.Camera.Starts, rig.Camera.Stops));
    }

    // ---- R15: an item that stalls --------------------------------------------------------------------

    /// <summary>One item of the device, on a thread of its own, that stalls behind the last check: in the push itself.</summary>
    private static Task StalledPush(VideoRig rig, string device, Stall stall)
    {
        if (device == "audio") rig.Bridge.OnPushAudio = stall.Here;
        else rig.Alice.OnPicture = stall.Here;
        Task item = Task.Factory.StartNew(
            () =>
            {
                if (device == "audio") rig.Media.OnMicrophone(new short[160], 8000, 1);
                else rig.Picture();
            }, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);
        Assert.True(stall.Reached(Patience), "no item came");
        return item;
    }

    private static int Told(VideoCore core, string command) => core.Inner.Commands.Count(c => c.StartsWith(command, StringComparison.Ordinal));

    private static readonly string[] Commands =
    {
        "dial", "answer", "unmute", "focus", "hold", "merge", "camera on", "camera off", "a mode's handler", "hang-up", "a phone's stop", "remove", "stop",
    };

    public static IEnumerable<object[]> CommandsOfEveryAccount() =>
        from device in new[] { "audio", "camera" }
        from own in new[] { true, false }
        from command in Commands
        where !(device == "camera" && own && command == "camera on") // no picture is taken before it: the test of the camera's off and on has it
        select new object[] { device, own, command };

    /// <summary>Runs a command of Alice (who has a call) or of Bob, and returns when it is over.</summary>
    private static async Task RunAsync(VideoRig rig, bool own, string command)
    {
        (VideoCore core, Phone phone, Account account) = own ? (rig.Alice, rig.Accounts.Phones[0], Alice) : (rig.Bob, rig.Accounts.Phones[1], Bob);
        Call call = phone.Calls[0];
        switch (command)
        {
            case "dial": rig.Accounts.StartCall(account, "2009"); break;
            case "answer": phone.IncomingCall!.Answer(); break;
            case "unmute": phone.IsMuted = false; break;
            case "focus": rig.Accounts.Focus(call); break;
            case "hold": rig.Accounts.Hold(call); break;
            case "merge": rig.Accounts.Merge(rig.Accounts.Phones.Select(p => p.Calls[0]).ToArray()); break;
            case "camera on": phone.IsCameraEnabled = true; break;
            case "camera off": phone.IsCameraEnabled = false; break;
            case "hang-up": call.HangUp(); break;
            case "a phone's stop": await phone.StopAsync(); break;
            case "remove": await rig.Accounts.RemoveAsync(account); break;
            case "stop": await rig.Accounts.StopAsync(); break;
            default:
                var told = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
                call.PropertyChanged += (_, e) =>
                {
                    if (e.PropertyName == nameof(Call.Mode)) told.TrySetResult();
                };
                rig.Bridge.SendMode(core.Key, LegMode.Private);
                await told.Task;
                break;
        }
    }

    [Theory]
    [MemberData(nameof(CommandsOfEveryAccount))]
    public async Task R15_an_item_that_stalls_in_its_push_blocks_no_command_of_any_account(string device, bool own, string command)
    {
        await using var rig = new VideoRig(MediaOptions.Automatic);
        using var stall = new Stall();
        await rig.Tell(rig.Alice, CoreChange.Answered, Live(1));
        await rig.Tell(rig.Bob, CoreChange.Answered, Live(1, video: false));
        VideoCore core = own ? rig.Alice : rig.Bob;
        Phone phone = rig.Accounts.Phones[own ? 0 : 1];
        if (command == "answer")
        {
            core.Inner.SendCall(CoreChange.Created, FakeCore.Incoming(2));
            await Until(() => phone.IncomingCall is not null, "another call rings");
        }
        if (command == "unmute") phone.IsMuted = true;
        if (command == "camera on") phone.IsCameraEnabled = false;
        if (command == "camera on" && own) await Until(() => rig.Camera.Stops == 1, "the camera closes");
        Task item = StalledPush(rig, device, stall);

        Task done = Task.Factory.StartNew(() => RunAsync(rig, own, command), CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default).Unwrap();
        bool blocked = await Task.WhenAny(done, Task.Delay(TimeSpan.FromSeconds(1))) != done;
        bool stalled = !item.IsCompleted;
        stall.Release();
        await item.WaitAsync(Patience);
        await done.WaitAsync(Patience);

        Assert.Equal((false, true), (blocked, stalled));
    }

    [Theory]
    [InlineData("audio")]
    [InlineData("camera")]
    public async Task R15_an_item_that_had_to_wait_for_another_is_checked_again_and_no_command_of_another_drops_it(string device)
    {
        foreach (bool ends in new[] { false, true })
        {
            await using var rig = new VideoRig(MediaOptions.Automatic);
            using var stall = new Stall();
            await rig.Tell(rig.Alice, CoreChange.Answered, Live(1));
            int Given() => device == "audio" ? Pushes(rig) : rig.Fed.Alice;
            Task first = StalledPush(rig, device, stall);
            var second = new Thread(() =>
            {
                if (device == "audio") rig.Media.OnMicrophone(new short[160], 8000, 1);
                else rig.Picture();
            }) { IsBackground = true };
            second.Start();
            await Until(() => (second.ThreadState & System.Threading.ThreadState.WaitSleepJoin) != 0, "the second item waits for the first");

            if (ends)
            {
                rig.Alice.Inner.SendCall(CoreChange.Ended, Over(1));
                await Until(() => (rig.Audio.Stops, rig.Camera.Stops) == (1, 1), "the run is over");
                rig.Alice.Inner.SendCall(CoreChange.Answered, Live(2)); // nothing but its run keeps the second item back
                await Until(() => rig.Accounts.Phones[0].ActiveCall is { State: CallState.Active }, "the next call");
            }
            else
            {
                Task dial = Task.Run(() => rig.Accounts.StartCall(Bob, "2005"));
                await Task.WhenAny(dial, Task.Delay(500));
            }
            stall.Release();
            await first.WaitAsync(Patience);
            Assert.True(second.Join(Patience));

            Assert.Equal(ends ? 1 : 2, Given());
        }
    }

    [Theory]
    [InlineData("audio")]
    [InlineData("camera")]
    public async Task R15_a_new_run_of_a_device_begins_only_when_an_item_that_stalls_in_its_push_is_over(string device)
    {
        await using var rig = new VideoRig(MediaOptions.Automatic);
        using var stall = new Stall();
        await rig.Tell(rig.Alice, CoreChange.Answered, Live(1));
        int Starts() => device == "audio" ? rig.Audio.Starts : rig.Camera.Starts;
        int OtherStarts() => device == "audio" ? rig.Camera.Starts : rig.Audio.Starts;
        int starts = -1;
        stall.GoesOn = () => starts = Starts();
        Task item = StalledPush(rig, device, stall);

        rig.Alice.Inner.SendCall(CoreChange.Ended, Over(1));
        await Until(() => (rig.Audio.Stops, rig.Camera.Stops) == (1, 1), "both devices close, whatever stalls");
        rig.Bob.Inner.SendCall(CoreChange.Answered, Live(1));
        await Until(() => OtherStarts() == 2, "the other device starts again");
        await Task.Delay(200);
        stall.Release();
        await item.WaitAsync(Patience);
        await Until(() => Starts() == 2, "the device starts again");

        Assert.Equal(1, starts);
    }

    [Fact]
    public async Task R15_a_picture_that_stalls_in_its_push_holds_up_the_next_run_of_the_camera_but_not_its_off_and_on()
    {
        await using var rig = new VideoRig(MediaOptions.Automatic);
        using var stall = new Stall();
        await rig.Tell(rig.Alice, CoreChange.Answered, Live(1));
        Phone alice = rig.Accounts.Phones[0];
        int starts = -1;
        stall.GoesOn = () => starts = rig.Camera.Starts;
        Task item = StalledPush(rig, "camera", stall);

        await Task.Run(() => alice.IsCameraEnabled = false).WaitAsync(TimeSpan.FromSeconds(1));
        await Until(() => rig.Camera.Stops == 1, "the camera closes, whatever stalls");
        Task on = Task.Run(() => alice.IsCameraEnabled = true);
        bool blocked = await Task.WhenAny(on, Task.Delay(TimeSpan.FromSeconds(1))) != on;
        await Task.Delay(200);
        stall.Release();
        await item.WaitAsync(Patience);
        await on.WaitAsync(Patience);
        await Until(() => rig.Camera.Starts == 2, "the camera starts again");

        Assert.Equal((false, 1), (blocked, starts));
    }

    [Fact]
    public async Task R15_a_picture_that_stalls_for_one_phone_is_checked_again_for_the_next_phone_whose_call_is_of_a_later_run()
    {
        await using var rig = new VideoRig(MediaOptions.Automatic);
        using var stall = new Stall();
        await rig.Tell(rig.Alice, CoreChange.Answered, Live(1));
        await rig.Tell(rig.Bob, CoreChange.Answered, Live(1));
        Task item = StalledPush(rig, "camera", stall); // Alice's comes first

        rig.Alice.Inner.SendCall(CoreChange.Ended, Over(1));
        rig.Bob.Inner.SendCall(CoreChange.Ended, Over(1));
        await Until(() => rig.Camera.Stops == 1, "the camera closes");
        rig.Bob.Inner.SendCall(CoreChange.Answered, Live(2));
        await Until(() => rig.Accounts.Phones[1].ActiveCall is { State: CallState.Active }, "Bob's next call");
        stall.Release();
        await item.WaitAsync(Patience);
        await Until(() => rig.Camera.Starts == 2, "the next run");
        await rig.Media.IdleAsync();

        Assert.Equal((1, 0), rig.Fed);
        rig.Picture();
        Assert.Equal((1, 1), rig.Fed);
    }

    [Theory]
    [InlineData("audio", "hang-up")]
    [InlineData("audio", "a phone's stop")]
    [InlineData("audio", "remove")]
    [InlineData("audio", "stop")]
    [InlineData("camera", "hang-up")]
    [InlineData("camera", "a phone's stop")]
    [InlineData("camera", "remove")]
    [InlineData("camera", "stop")]
    public async Task R17_no_command_that_ends_a_call_waits_for_an_item_that_stalls_in_its_push(string device, string how)
    {
        await using var rig = new VideoRig(MediaOptions.Automatic);
        using var stall = new Stall();
        await rig.Tell(rig.Alice, CoreChange.Answered, Live(1));
        Phone alice = rig.Accounts.Phones[0];
        Task item = StalledPush(rig, device, stall);

        Task next = Task.Run(() => rig.Accounts.StartCall(Bob, "2005")); // a command beside it keeps it back neither
        await Task.Delay(100);
        await Task.Run(async () =>
        {
            if (how == "hang-up") alice.Calls.Single().HangUp();
            else await (how switch { "remove" => rig.Accounts.RemoveAsync(Alice), "stop" => rig.Accounts.StopAsync(), _ => alice.StopAsync() });
        }).WaitAsync(TimeSpan.FromSeconds(1));
        stall.Release();
        await item.WaitAsync(Patience);
        await next.WaitAsync(Patience);
    }

    /// <summary>A driver that marks its items with the run that it was started for, as those of Windows do.</summary>
    private sealed class RunDriver(DeviceInput input, Action<DeviceInput.Item> give) : IAudioDriver, ICameraDriver
    {
        private readonly System.Collections.Concurrent.ConcurrentQueue<long> _runs = new();
        public int Stops;
        public Action? Closed;
        public Task Opening = Task.CompletedTask;
        public int Starts => _runs.Count;

        public Task StartAsync(bool microphone, CancellationToken cancellationToken = default) => StartAsync(cancellationToken);

        public Task StartAsync(CancellationToken cancellationToken = default)
        {
            _runs.Enqueue(input.Run);
            return Opening;
        }

        public void Stop()
        {
            Closed?.Invoke();
            Interlocked.Increment(ref Stops);
        }

        public void Play(ReadOnlyMemory<short> samples, int sampleRate) { }

        /// <summary>A callback of the start of that number begins.</summary>
        public DeviceInput.Item Begin(int start) => input.Take(_runs.ElementAt(start));

        /// <summary>It goes on: it gives what it has captured.</summary>
        public void GoOn(DeviceInput.Item item) => give(item);
    }

    /// <summary>WindowsAccounts (Alice and Bob) or WindowsPhone (Alice), with drivers that know their runs.</summary>
    private sealed class WindowsRig : IAsyncDisposable
    {
        private readonly Accounts? _accounts;
        private readonly FakeBridge _bridge = new();
        public Accounts Accounts => _accounts!;
        public readonly VideoCore AliceCore = new(101), BobCore = new(102);
        public readonly Phone Alice;
        public readonly Phone? Bob;
        public RunDriver Audio = null!, Camera = null!;

        /// <summary>With Alice's phone made on the context.</summary>
        public static WindowsRig On(SynchronizationContext context, string what)
        {
            SynchronizationContext? before = SynchronizationContext.Current;
            SynchronizationContext.SetSynchronizationContext(context);
            try
            {
                return new WindowsRig(what);
            }
            finally
            {
                SynchronizationContext.SetSynchronizationContext(before);
            }
        }

        public WindowsRig(string what)
        {
            IAudioDriver MakeAudio(DeviceInput input, AudioItemCaptured give) => Audio = new(input, item => give(item, new short[160], 8000, 1));
            ICameraDriver MakeCamera(DeviceInput input, PictureItemCaptured give) =>
                Camera = new(input, item => give(item, PixelFormat.Nv12, 16, 16, new byte[256], 16, new byte[128], 16, 0));
            if (what == "phone")
            {
                Alice = new Phone(AliceCore, MediaOptions.Custom, BridgeMediaTests.Alice);
                WindowsPhone.Run(Alice, MediaOptions.Automatic, MakeAudio, MakeCamera);
                return;
            }
            _accounts = WindowsAccounts.Run(new Accounts(_bridge, (account, _) => account.User == "2001" ? AliceCore : BobCore, MediaOptions.Custom),
                MediaOptions.Automatic, MakeAudio, MakeCamera);
            Alice = _accounts.Add(BridgeMediaTests.Alice);
            Bob = _accounts.Add(BridgeMediaTests.Bob);
        }

        public RunDriver Driver(string device) => device == "audio" ? Audio : Camera;

        /// <summary>How many items of the device have reached a Core.</summary>
        public int Given(string device) => device == "camera" ? AliceCore.Pictures.Count + BobCore.Pictures.Count
            : AliceCore.Sounds + _bridge.Commands.Count(c => c.StartsWith("push_audio", StringComparison.Ordinal));

        public ValueTask DisposeAsync() => _accounts?.DisposeAsync() ?? Alice.DisposeAsync();
    }

    public static IEnumerable<object[]> LaterRuns() =>
        from what in new[] { "accounts", "phone" }
        from device in new[] { "audio", "camera" }
        from through in new[] { "the next call", "a hung close", "the camera's off and on" }
        where device == "camera" || through != "the camera's off and on"
        select new object[] { what, device, through };

    [Theory]
    [MemberData(nameof(LaterRuns))]
    public async Task R15_a_callback_of_an_earlier_run_that_stalls_in_its_driver_gives_nothing_to_a_later_run(string what, string device, string through)
    {
        await using var rig = new WindowsRig(what);
        using var release = new Hold();
        RunDriver driver = rig.Driver(device);
        rig.AliceCore.Inner.SendCall(CoreChange.Answered, Live(1));
        await Until(() => driver.Starts == 1, "the first run");
        await Task.Delay(100); // it has been settled
        driver.GoOn(driver.Begin(0));
        Assert.Equal(1, rig.Given(device));
        DeviceInput.Item stalled = driver.Begin(0);

        if (through == "a hung close") driver.Closed = release.Task.Wait;
        if (through == "the camera's off and on")
        {
            rig.Alice.IsCameraEnabled = false;
            await Until(() => driver.Stops == 1, "the camera closes");
            rig.Alice.IsCameraEnabled = true;
        }
        else
        {
            rig.AliceCore.Inner.SendCall(CoreChange.Ended, Over(1));
            await Until(() => rig.Alice.ActiveCall is null, "call 1 is over");
            if (through == "the next call") await Until(() => driver.Stops == 1, "the device closes");
            rig.AliceCore.Inner.SendCall(CoreChange.Answered, Live(2));
            await Until(() => rig.Alice.ActiveCall is { State: CallState.Active }, "call 2");
        }
        if (through == "a hung close")
        {
            await Task.Delay(100);
            driver.GoOn(stalled);
            Assert.Equal((1, 1), (driver.Starts, rig.Given(device))); // call 2 is up, its run has not begun
            release.Release();
        }
        await Until(() => driver.Starts == 2, "the second run");
        await Task.Delay(100);

        driver.GoOn(stalled);
        Assert.Equal(1, rig.Given(device));
        driver.GoOn(driver.Begin(0)); // its callback begins only now
        Assert.Equal(1, rig.Given(device));
        driver.GoOn(driver.Begin(1));
        Assert.Equal(2, rig.Given(device));
    }

    public static IEnumerable<object[]> OthersCommands() =>
        (from device in new[] { "audio", "camera" }
         from began in new[]
         {
             "nothing", "a dial that the Core refuses", "dial", "answer", "a call that becomes active", "the camera on, which is on already",
             "the camera on", "the camera off", "unmute",
         }
         select new object[] { "accounts", device, began })
        .Concat(
         from device in new[] { "audio", "camera" }
         from began in new[] { "dial", "a call that becomes active", "the camera on, which is on already" }
         select new object[] { "phone", device, began });

    [Theory]
    [MemberData(nameof(OthersCommands))]
    public async Task R15_nothing_in_hand_for_a_live_call_is_dropped_because_of_a_command_or_a_call_of_another(string what, string device, string began)
    {
        await using var rig = new WindowsRig(what);
        RunDriver driver = rig.Driver(device);
        (VideoCore core, Phone other) = rig.Bob is null ? (rig.AliceCore, rig.Alice) : (rig.BobCore, rig.Bob);
        int ForAlice() => device == "camera" ? rig.AliceCore.Pictures.Count : rig.Given(device);
        rig.AliceCore.Inner.SendCall(CoreChange.Answered, Live(1));
        await Until(() => driver.Starts == 1, "the device runs");
        await Task.Delay(100);
        if (began == "answer")
        {
            core.Inner.SendCall(CoreChange.Created, FakeCore.Incoming(2));
            await Until(() => other.IncomingCall is not null, "another call rings");
        }
        if (began == "the camera on") other.IsCameraEnabled = false;
        if (began == "unmute") other.IsMuted = true;
        DeviceInput.Item inHand = driver.Begin(0);

        switch (began)
        {
            case "nothing": break;
            case "dial": other.StartCall("2005"); break;
            case "a dial that the Core refuses":
                core.Inner.Refuse("dial", PhoneError.Busy);
                Assert.Throws<PhoneException>(() => other.StartCall("2005"));
                break;
            case "answer": other.IncomingCall!.Answer(); break;
            case "the camera off": other.IsCameraEnabled = false; break;
            case "unmute": other.IsMuted = false; break;
            case "a call that becomes active":
                core.Inner.SendCall(CoreChange.Answered, Live(2));
                await Until(() => other.Calls.Any(c => c.Id == 2 && c.State == CallState.Active), "another call is up");
                await Task.Delay(100);
                break;
            default: other.IsCameraEnabled = true; break;
        }
        int before = ForAlice();
        driver.GoOn(inHand);

        Assert.Equal((1, 1, 0), (ForAlice() - before, driver.Starts, driver.Stops));
    }

    [Theory]
    [InlineData("audio")]
    [InlineData("camera")]
    public async Task R15_an_item_that_stalls_in_the_push_of_WindowsPhone_blocks_no_command_and_holds_up_the_next_run(string device)
    {
        await using var rig = new WindowsRig("phone");
        using var stall = new Stall();
        RunDriver driver = rig.Driver(device);
        rig.Alice.StartCall("2003");
        rig.AliceCore.Inner.SendCall(CoreChange.Answered, Live(1));
        await Until(() => driver.Starts == 1, "the device runs");
        await Task.Delay(100);
        int starts = -1;
        stall.GoesOn = () => starts = driver.Starts;
        if (device == "audio") rig.AliceCore.OnSound = stall.Here;
        else rig.AliceCore.OnPicture = stall.Here;
        Task item = Task.Factory.StartNew(() => driver.GoOn(driver.Begin(0)), CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);
        Assert.True(stall.Reached(Patience), "no item came");

        Task commands = Task.Factory.StartNew(
            () =>
            {
                rig.Alice.IsMuted = true;
                rig.Alice.IsMuted = false;
                rig.Alice.IsCameraEnabled = true;
                rig.Alice.Calls[0].Hold();
                rig.Alice.Calls[0].HangUp();
                rig.AliceCore.Inner.SendCall(CoreChange.Ended, Over(1));
                if (!SpinWait.SpinUntil(() => driver.Stops == 1, Patience)) throw new TimeoutException("the device does not close");
                rig.Alice.StartCall("2003");
                rig.AliceCore.Inner.SendCall(CoreChange.Answered, Live(2));
                if (!SpinWait.SpinUntil(() => rig.Alice.ActiveCall is { State: CallState.Active }, Patience)) throw new TimeoutException("call 2");
            }, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);
        bool blocked = await Task.WhenAny(commands, Task.Delay(TimeSpan.FromSeconds(1))) != commands;
        await Task.Delay(200);
        bool stopped = true;
        if (!blocked) stopped = await Task.Run(() => rig.Alice.StopAsync().Wait(Patience)); // the stall lasts longer: it is released after this
        stall.Release();
        await item.WaitAsync(Patience);
        await commands.WaitAsync(Patience);

        Assert.Equal((false, true, 1), (blocked, stopped, starts));
    }

    [Theory]
    [InlineData("audio")]
    [InlineData("camera")]
    public async Task R15_an_item_of_WindowsPhone_that_had_to_wait_for_another_is_checked_again(string device)
    {
        await using var rig = new WindowsRig("phone");
        using var stall = new Stall();
        RunDriver driver = rig.Driver(device);
        rig.AliceCore.Inner.SendCall(CoreChange.Answered, Live(1));
        await Until(() => driver.Starts == 1, "the device runs");
        await Task.Delay(100);
        if (device == "audio") rig.AliceCore.OnSound = stall.Here;
        else rig.AliceCore.OnPicture = stall.Here;
        Task first = Task.Factory.StartNew(() => driver.GoOn(driver.Begin(0)), CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);
        Assert.True(stall.Reached(Patience), "no item came");
        var second = new Thread(() => driver.GoOn(driver.Begin(0))) { IsBackground = true };
        second.Start();
        await Until(() => (second.ThreadState & System.Threading.ThreadState.WaitSleepJoin) != 0, "the second item waits for the first");

        rig.AliceCore.Inner.SendCall(CoreChange.Ended, Over(1));
        await Until(() => driver.Stops == 1, "the run is over");
        rig.AliceCore.Inner.SendCall(CoreChange.Answered, Live(2));
        await Until(() => rig.Alice.ActiveCall is { State: CallState.Active }, "the next call");
        stall.Release();
        await first.WaitAsync(Patience);
        Assert.True(second.Join(Patience));

        Assert.Equal(1, rig.Given(device));
    }

    [Theory]
    [InlineData("audio")]
    [InlineData("camera")]
    public async Task R17_while_a_new_run_waits_for_an_item_that_stalls_its_call_still_ends_and_the_run_does_not_begin(string device)
    {
        await using var rig = new VideoRig(MediaOptions.Automatic);
        using var stall = new Stall();
        await rig.Tell(rig.Alice, CoreChange.Answered, Live(1));
        Phone bob = rig.Accounts.Phones[1];
        int Starts(string which) => which == "audio" ? rig.Audio.Starts : rig.Camera.Starts;
        string other = device == "audio" ? "camera" : "audio";
        Task item = StalledPush(rig, device, stall);
        rig.Alice.Inner.SendCall(CoreChange.Ended, Over(1));
        await Until(() => (rig.Audio.Stops, rig.Camera.Stops) == (1, 1), "both devices close");
        rig.Bob.Inner.SendCall(CoreChange.Answered, Live(1));
        await Until(() => Starts(other) == 2, "the other device starts again");
        await Task.Delay(100); // the stalled one's start waits

        rig.Bob.Inner.SendCall(CoreChange.Ended, Over(1));
        // Long limits: only this test ends the stall, afterwards, so what waits for it is never in time.
        bool over = await InTime(() => bob.Calls.Single().State == CallState.Ended && rig.Audio.Stops + rig.Camera.Stops == 3);
        Task stop = rig.Accounts.StopAsync();
        bool stopped = await Task.WhenAny(stop, Task.Delay(Patience)) == stop;
        stall.Release();
        await item.WaitAsync(Patience);
        await stop.WaitAsync(Patience);
        await rig.Media.IdleAsync().WaitAsync(Patience);

        Assert.Equal((true, true, 1), (over, stopped, Starts(device)));
    }

    [Fact]
    public async Task R15_a_handler_of_DeviceFailed_holds_up_no_later_buffer_and_no_dial()
    {
        await using var rig = new VideoRig(MediaOptions.Automatic);
        await rig.Tell(rig.Alice, CoreChange.Answered, Live(1));
        rig.Bridge.Refuse("push_audio", PhoneError.WrongState);
        bool? went = null;
        int told = 0;
        rig.Media.DeviceFailed += (_, _) =>
        {
            if (Interlocked.Increment(ref told) != 1) return;
            went = Task.Factory.StartNew(
                () =>
                {
                    rig.Media.OnMicrophone(new short[160], 8000, 1);
                    rig.Accounts.StartCall(Bob, "2005");
                }, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default).Wait(TimeSpan.FromSeconds(1));
        };

        rig.Media.OnMicrophone(new short[160], 8000, 1);

        Assert.True(went);
    }

    // ---- The devices do not need the context of the phone ---------------------------------------------

    /// <summary>A context that runs its posts until it is told to drop them, to throw or to block.</summary>
    private sealed class FailingContext(Hold release) : SynchronizationContext
    {
        private int _failed;
        public volatile string How = "runs";
        public int Failed => Volatile.Read(ref _failed);

        public override void Post(SendOrPostCallback d, object? state)
        {
            string how = How;
            if (how == "runs")
            {
                base.Post(d, state);
                return;
            }
            Interlocked.Increment(ref _failed);
            if (how == "throws") throw new InvalidOperationException("the context is gone");
            if (how == "blocks") release.Task.Wait();
            if (how == "is slow") Thread.Sleep(20);
        }
    }

    /// <summary>A video call of Alice with both devices running, and an app that follows her phone and the call, so that there are notices to post.</summary>
    private static async Task CallAsync(WindowsRig rig)
    {
        rig.Alice.PropertyChanged += (_, _) => { };
        rig.AliceCore.Inner.SendCall(CoreChange.Answered, Live(1));
        await Until(() => (rig.Audio.Starts, rig.Camera.Starts) == (1, 1), "the devices start");
        rig.Alice.Calls.Single().PropertyChanged += (_, _) => { };
        await Task.Delay(100); // they have been settled
    }

    /// <summary>The context fails from now on; with <paramref name="earlier"/> it has failed for a notice already.</summary>
    private static async Task FailAsync(WindowsRig rig, FailingContext context, string how, bool earlier)
    {
        context.How = how;
        if (!earlier) return;
        rig.AliceCore.Inner.SendCall(CoreChange.Held, Live(1) with { Held = true });
        await Until(() => context.Failed > 0, "a notice fails");
    }

    private static (int, int) Taken(WindowsRig rig)
    {
        (int sounds, int pictures) = (rig.Given("audio"), rig.Given("camera"));
        rig.Audio.GoOn(rig.Audio.Begin(0));
        rig.Camera.GoOn(rig.Camera.Begin(0));
        return (rig.Given("audio") - sounds, rig.Given("camera") - pictures);
    }

    public static IEnumerable<object[]> Contexts() =>
        from what in new[] { "phone", "accounts" } from how in new[] { "drops", "throws", "blocks" } from earlier in new[] { false, true }
        select new object[] { what, how, earlier };

    [Theory]
    [MemberData(nameof(Contexts))]
    public async Task The_devices_close_at_the_end_of_a_call_whatever_the_context_of_its_phone_does(string what, string how, bool earlier)
    {
        using var last = new Hold(); // released again after the rig below, if it must be
        var context = new FailingContext(last);
        await using var rig = WindowsRig.On(context, what);
        using var release = new Releasing(last);
        await CallAsync(rig);
        await FailAsync(rig, context, how, earlier);

        rig.AliceCore.Inner.SendCall(CoreChange.Ended, Over(1));

        await Until(() => (rig.Audio.Stops, rig.Camera.Stops) == (1, 1), "the devices close");
        Assert.Equal((0, 0), Taken(rig));
        await Until(() => context.Failed > 0, "a notice has failed");
        Assert.Equal((1, 1), (rig.Audio.Starts, rig.Camera.Starts));
    }

    /// <summary>Releases, before the rig that was declared before it is disposed.</summary>
    private sealed class Releasing(Hold hold) : IDisposable
    {
        public void Dispose() => hold.Release();
    }

    public static IEnumerable<object[]> Stopping() =>
        from stop in new[] { ("phone", "a phone's stop"), ("accounts", "a phone's stop"), ("accounts", "remove"), ("accounts", "stop") }
        from how in new[] { "drops", "throws", "blocks" }
        from earlier in new[] { false, true }
        select new object[] { stop.Item1, stop.Item2, how, earlier };

    private static Task StopAsync(WindowsRig rig, string stop) =>
        stop switch { "remove" => rig.Accounts.RemoveAsync(Alice), "stop" => rig.Accounts.StopAsync(), _ => rig.Alice.StopAsync() };

    [Theory]
    [MemberData(nameof(Stopping))]
    public async Task R17_a_stop_begins_to_close_the_devices_before_the_Core_is_asked_whatever_the_context_of_the_phone_does(
        string what, string stop, string how, bool earlier)
    {
        using var last = new Hold();
        var context = new FailingContext(last);
        await using var rig = WindowsRig.On(context, what);
        using var held = new Hold();
        using var release = new Releasing(last);
        await CallAsync(rig);
        await FailAsync(rig, context, how, earlier);
        rig.AliceCore.Inner.StopHeld = held.Task;
        bool? closed = null;
        rig.AliceCore.Inner.OnStopAsked = () => closed ??= SpinWait.SpinUntil(() => (rig.Audio.Stops, rig.Camera.Stops) == (1, 1), TimeSpan.FromSeconds(2));

        Task stopping = StopAsync(rig, stop);
        (int, int) taken = Taken(rig); // at once
        await Until(() => closed is not null, "the Core is asked");
        CallState state = rig.Alice.Calls.Single().State;
        held.Release();
        last.Release();
        await stopping.WaitAsync(Patience);

        Assert.Equal(((0, 0), true, CallState.Active), (taken, closed, state));
        Assert.Equal((1, 1, 1, 1), (rig.Audio.Starts, rig.Audio.Stops, rig.Camera.Starts, rig.Camera.Stops));
    }

    [Theory]
    [InlineData("phone", "runs")]
    [InlineData("phone", "drops")]
    [InlineData("phone", "throws")]
    [InlineData("phone", "blocks")]
    [InlineData("accounts", "runs")]
    [InlineData("accounts", "blocks")]
    public async Task R17_a_start_that_still_runs_at_a_phones_stop_is_closed_and_a_call_that_starts_during_the_stop_opens_nothing(string what, string how)
    {
        using var last = new Hold();
        var context = new FailingContext(last);
        await using var rig = WindowsRig.On(context, what);
        using var opening = new Hold();
        using var held = new Hold();
        using var release = new Releasing(last);
        rig.Alice.PropertyChanged += (_, _) => { };
        rig.Audio.Opening = rig.Camera.Opening = opening.Task;
        rig.AliceCore.Inner.StopHeld = held.Task;
        rig.AliceCore.Inner.SendCall(CoreChange.Answered, Live(1));
        await Until(() => (rig.Audio.Starts, rig.Camera.Starts) == (1, 1), "both starts run");
        context.How = how;

        Task stopping = rig.Alice.StopAsync();
        Assert.Equal((0, 0), Taken(rig));
        opening.Release();
        await Until(() => (rig.Audio.Stops, rig.Camera.Stops) == (1, 1), "the late starts are closed");
        rig.AliceCore.Inner.SendCall(CoreChange.Ended, Over(1));
        rig.AliceCore.Inner.SendCall(CoreChange.Answered, Live(2)); // the Core may still tell of it
        await Task.Delay(200);
        last.Release();
        await Until(() => rig.Alice.ActiveCall is { Id: 2, State: CallState.Active }, "a call that starts during the stop");
        await Task.Delay(200);
        Assert.Equal((0, 0), Taken(rig));
        held.Release();
        await stopping.WaitAsync(Patience);

        Assert.Equal((1, 1, 1, 1), (rig.Audio.Starts, rig.Audio.Stops, rig.Camera.Starts, rig.Camera.Stops));
    }

    [Theory]
    [InlineData("phone", "drops")]
    [InlineData("phone", "throws")]
    [InlineData("phone", "blocks")]
    [InlineData("accounts", "throws")]
    [InlineData("accounts", "blocks")]
    public async Task The_camera_closes_when_it_is_switched_off_whatever_the_context_of_its_phone_does(string what, string how)
    {
        using var last = new Hold();
        var context = new FailingContext(last);
        await using var rig = WindowsRig.On(context, what);
        using var release = new Releasing(last);
        await CallAsync(rig);
        context.How = how;

        Task off = Task.Factory.StartNew(
            () => Record.Exception(() => rig.Alice.IsCameraEnabled = false), CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);

        await Until(() => rig.Camera.Stops == 1, "the camera closes");
        last.Release();
        await off.WaitAsync(Patience);
        Assert.Equal((1, 0), (context.Failed, rig.Audio.Stops));
    }

    [Theory]
    [InlineData("a phone's stop")]
    [InlineData("the end of the call")]
    public async Task The_shared_camera_closes_whatever_the_context_does_though_the_call_of_another_account_keeps_the_microphone(string how)
    {
        using var last = new Hold();
        var context = new FailingContext(last);
        await using var rig = WindowsRig.On(context, "accounts");
        using var held = new Hold();
        using var release = new Releasing(last);
        await CallAsync(rig);
        rig.BobCore.Inner.SendCall(CoreChange.Answered, Live(1, video: false));
        await Until(() => rig.Bob!.ActiveCall is { State: CallState.Active }, "Bob's call");
        await FailAsync(rig, context, "blocks", earlier: true);
        rig.AliceCore.Inner.StopHeld = held.Task;

        Task stopping = Task.CompletedTask;
        if (how == "a phone's stop") stopping = rig.Alice.StopAsync();
        else rig.AliceCore.Inner.SendCall(CoreChange.Ended, Over(1));
        await Until(() => rig.Camera.Stops == 1, "the camera closes");
        (int, int) taken = Taken(rig);
        held.Release();
        last.Release();
        await stopping.WaitAsync(Patience);

        Assert.Equal(((1, 0), 0, 1), (taken, rig.Audio.Stops, rig.Camera.Starts));
    }

    [Theory]
    [InlineData("phone")]
    [InlineData("accounts")]
    public async Task The_end_of_one_of_two_live_calls_of_a_phone_does_not_close_the_devices_of_the_other(string what)
    {
        using var last = new Hold();
        var context = new FailingContext(last);
        await using var rig = WindowsRig.On(context, what);
        using var release = new Releasing(last);
        await CallAsync(rig);
        rig.AliceCore.Inner.SendCall(CoreChange.Answered, Live(2));
        await Until(() => rig.Alice.ActiveCall is { Id: 2, State: CallState.Active }, "two live calls");
        Call second = rig.Alice.Calls[1];
        await FailAsync(rig, context, "blocks", earlier: true); // the end is seen, and not applied

        rig.AliceCore.Inner.SendCall(CoreChange.Ended, Over(2));
        await Until(() => !rig.Alice.IsLive(second), "the end is seen");
        await Task.Delay(200);
        (int, int) taken = Taken(rig);
        last.Release();
        await Until(() => second.State == CallState.Ended, "the end is applied");
        await Task.Delay(100);

        Assert.Equal((1, 1), taken);
        Assert.Equal((1, 0, 1, 0), (rig.Audio.Starts, rig.Audio.Stops, rig.Camera.Starts, rig.Camera.Stops));
    }

    [Theory]
    [InlineData("phone")]
    [InlineData("accounts")]
    public async Task Answers_and_ends_of_calls_queued_behind_a_blocked_loop_open_no_device(string what)
    {
        using var last = new Hold();
        var context = new FailingContext(last);
        await using var rig = WindowsRig.On(context, what);
        using var release = new Releasing(last);
        await CallAsync(rig);
        await FailAsync(rig, context, "blocks", earlier: true);
        rig.AliceCore.Inner.SendCall(CoreChange.Ended, Over(1));
        for (ulong id = 2; id <= 21; id++)
        {
            rig.AliceCore.Inner.SendCall(CoreChange.Answered, Live(id));
            rig.AliceCore.Inner.SendCall(CoreChange.Ended, Over(id));
        }
        await Until(() => (rig.Audio.Stops, rig.Camera.Stops) == (1, 1) && rig.AliceCore.Inner.Queue.Count == 0, "every end is read");
        await Task.Delay(100);

        context.How = "is slow"; // each answer stays applied for a while before its end is
        last.Release();
        await Until(() => rig.Alice.Calls.Count == 21 && rig.Alice.Calls.All(c => c.State == CallState.Ended), "all are applied");
        await Task.Delay(100);

        Assert.Equal((1, 1, 1, 1), (rig.Audio.Starts, rig.Audio.Stops, rig.Camera.Starts, rig.Camera.Stops));
    }

    [Theory]
    [InlineData("phone")]
    [InlineData("accounts")]
    public async Task An_answer_whose_own_notice_blocks_opens_the_devices(string what)
    {
        using var last = new Hold();
        var context = new FailingContext(last);
        await using var rig = WindowsRig.On(context, what);
        using var release = new Releasing(last);
        rig.Alice.PropertyChanged += (_, _) => { };
        context.How = "blocks";

        rig.AliceCore.Inner.SendCall(CoreChange.Answered, Live(1));

        await Until(() => context.Failed > 0, "its notice blocks");
        await Until(() => (rig.Audio.Starts, rig.Camera.Starts) == (1, 1), "the devices open");
    }
}
