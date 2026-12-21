using WiseSip;
using WiseSip.Windows;
using Xunit;

namespace WiseSip.Windows.Tests;

public sealed class MediaControllerTests
{
    private sealed class FakeAudio : IAudioDriver
    {
        public int Starts;
        public int Stops;
        public readonly List<bool> Microphones = new();
        public bool DenyMicrophone;
        public Exception? StartError; // thrown by the next start only
        public Task? Gate;
        public readonly TaskCompletionSource Entered = new(TaskCreationOptions.RunContinuationsAsynchronously);

        public async Task StartAsync(bool microphone, CancellationToken cancellationToken = default)
        {
            Interlocked.Increment(ref Starts);
            lock (Microphones) Microphones.Add(microphone);
            Entered.TrySetResult();
            if (Gate is not null) await Gate;
            if (StartError is { } error)
            {
                StartError = null;
                throw error;
            }
            if (microphone && DenyMicrophone) throw new MicrophoneAccessDeniedException();
        }

        public void Stop() => Interlocked.Increment(ref Stops);

        public void Play(ReadOnlyMemory<short> samples, int sampleRate)
        {
        }
    }

    private sealed class FakeCamera : ICameraDriver
    {
        public int Starts;
        public int Stops;

        public Task StartAsync(CancellationToken cancellationToken = default)
        {
            Interlocked.Increment(ref Starts);
            return Task.CompletedTask;
        }

        public void Stop() => Interlocked.Increment(ref Stops);
    }

    private static (MediaController Controller, FakeAudio Audio, FakeCamera Camera) Make(MediaOptions mode)
    {
        var audio = new FakeAudio();
        var camera = new FakeCamera();
        return (new MediaController(mode, audio, camera), audio, camera);
    }

    [Fact]
    public async Task AutomaticVideoCall_StartsEachDriverOnceAndStopsEachOnceWhenItEnds()
    {
        var (controller, audio, camera) = Make(MediaOptions.Automatic);

        controller.Update(liveCall: 1, video: true, cameraEnabled: true);
        await controller.IdleAsync();
        Assert.Equal((1, 0), (audio.Starts, audio.Stops));
        Assert.Equal((1, 0), (camera.Starts, camera.Stops));
        Assert.Equal(new[] { true }, audio.Microphones);

        controller.Update(liveCall: null, video: false, cameraEnabled: true);
        await controller.IdleAsync();
        Assert.Equal((1, 1), (audio.Starts, audio.Stops));
        Assert.Equal((1, 1), (camera.Starts, camera.Stops));
    }

    [Fact]
    public async Task CameraDisabled_NeverStartsTheCamera_AndTheAudioStillRuns()
    {
        var (controller, audio, camera) = Make(MediaOptions.Automatic);

        controller.Update(liveCall: 1, video: true, cameraEnabled: false);
        await controller.IdleAsync();
        controller.Update(liveCall: null, video: false, cameraEnabled: false);
        await controller.IdleAsync();

        Assert.Equal((1, 1), (audio.Starts, audio.Stops));
        Assert.Equal((0, 0), (camera.Starts, camera.Stops));
    }

    [Fact]
    public async Task AudioOnlyCall_NeverStartsTheCamera()
    {
        var (controller, audio, camera) = Make(MediaOptions.Automatic);

        controller.Update(liveCall: 1, video: false, cameraEnabled: true);
        await controller.IdleAsync();

        Assert.Equal(1, audio.Starts);
        Assert.Equal(0, camera.Starts);
    }

    [Fact]
    public async Task Synthetic_RunsTheSpeakerWithoutMicrophoneOrCamera()
    {
        var (controller, audio, camera) = Make(MediaOptions.Synthetic);

        controller.Update(liveCall: 1, video: true, cameraEnabled: true);
        await controller.IdleAsync();

        Assert.Equal(new[] { false }, audio.Microphones);
        Assert.Equal(0, camera.Starts);
    }

    [Fact]
    public async Task Custom_StartsNothing()
    {
        var (controller, audio, camera) = Make(MediaOptions.Custom);

        controller.Update(liveCall: 1, video: true, cameraEnabled: true);
        await controller.IdleAsync();

        Assert.Equal(0, audio.Starts);
        Assert.Equal(0, camera.Starts);
    }

    [Fact]
    public async Task MicrophoneDenied_TheCallStaysUpWithTheSpeakerOnly()
    {
        var (controller, audio, _) = Make(MediaOptions.Automatic);
        audio.DenyMicrophone = true;

        controller.Update(liveCall: 1, video: false, cameraEnabled: true);
        await controller.IdleAsync();
        controller.Update(liveCall: null, video: false, cameraEnabled: true);
        await controller.IdleAsync();

        Assert.Equal(new[] { true, false }, audio.Microphones);
        Assert.Equal(1, audio.Stops);
    }

    [Fact]
    public async Task StartThatReturnsAfterTheCallEnded_IsStoppedOnce()
    {
        var (controller, audio, _) = Make(MediaOptions.Automatic);
        var release = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        audio.Gate = release.Task;

        controller.Update(liveCall: 1, video: false, cameraEnabled: true);
        await audio.Entered.Task.WaitAsync(TimeSpan.FromSeconds(10));
        controller.Update(liveCall: null, video: false, cameraEnabled: true);
        release.SetResult();
        await controller.IdleAsync();

        Assert.Equal((1, 1), (audio.Starts, audio.Stops));
    }

    // An audio driver that records when each start begins and each stop ends, and can hold its first stop.
    private sealed class OrderedAudio : IAudioDriver
    {
        private readonly object _gate = new();
        private readonly List<string> _log = new();
        public readonly ManualResetEventSlim HoldStop = new();
        public readonly ManualResetEventSlim StopEntered = new();
        public bool HoldFirstStop;
        private int _stops;

        public IReadOnlyList<string> Log { get { lock (_gate) return _log.ToArray(); } }

        public Task StartAsync(bool microphone, CancellationToken cancellationToken = default)
        {
            lock (_gate) _log.Add("start");
            return Task.CompletedTask;
        }

        public void Stop()
        {
            if (HoldFirstStop && Interlocked.Increment(ref _stops) == 1)
            {
                StopEntered.Set();
                HoldStop.Wait(TimeSpan.FromSeconds(20));
            }
            lock (_gate) _log.Add("stop");
        }

        public void Play(ReadOnlyMemory<short> samples, int sampleRate)
        {
        }
    }

    [Fact]
    public async Task AStopThatIsUnderWay_IsFinishedBeforeTheNextStartBegins()
    {
        var audio = new OrderedAudio { HoldFirstStop = true };
        var controller = new MediaController(MediaOptions.Synthetic, audio, new FakeCamera());

        controller.Update(liveCall: 1, video: false, cameraEnabled: false);
        await controller.IdleAsync();
        Task ending = Task.Run(() => controller.Update(null, false, false));
        Assert.True(audio.StopEntered.Wait(TimeSpan.FromSeconds(10)), "the stop did not begin");
        Task again = Task.Run(() => controller.Update(liveCall: 2, video: false, cameraEnabled: false)); // a new call, while the old graph is still going down
        await Task.Delay(300);
        audio.HoldStop.Set();
        await Task.WhenAll(ending, again);
        await controller.IdleAsync();

        Assert.Equal(new[] { "start", "stop", "start" }, audio.Log); // the late stop must not reach the new graph
    }

    [Fact]
    public async Task ADeviceFailedHandlerThatThrows_DoesNotStopLaterStarts()
    {
        var audio = new FakeAudio { StartError = new InvalidOperationException("no device") };
        var controller = new MediaController(MediaOptions.Synthetic, audio, new FakeCamera());
        controller.DeviceFailed += (_, _) => throw new InvalidOperationException("the app's handler is broken");

        controller.Update(liveCall: 1, video: false, cameraEnabled: false);
        Exception? first = await Record.ExceptionAsync(controller.IdleAsync);
        controller.Update(null, false, false);
        controller.Update(liveCall: 2, video: false, cameraEnabled: false);
        Exception? later = await Record.ExceptionAsync(controller.IdleAsync);

        Assert.Null(first);
        Assert.Null(later);
        Assert.Equal(2, audio.Starts); // the second call's device started
    }
}
