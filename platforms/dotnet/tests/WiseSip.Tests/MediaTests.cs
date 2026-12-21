using System.Diagnostics;
using System.Runtime.CompilerServices;
using Xunit;

// The tests of this assembly register the same users on one server, so no two of them run at the same time (a second
// registration of a user replaces the first one's contact). The conformance tests and these play whole calls.
[assembly: CollectionBehavior(DisableTestParallelization = true)]

namespace WiseSip.Tests;

public sealed class MediaTests
{
    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(20);

    /// <summary>Two real phones in one call: A feeds its own pictures and audio (<see cref="MediaOptions.Custom"/>), B sends the tone and the synthetic camera and reads what A sends.</summary>
    private sealed class Pair : IAsyncDisposable
    {
        public required Phone A { get; init; }
        public required Phone B { get; init; }
        public required Call CallA { get; init; }
        public required Call CallB { get; init; }

        public static async Task<Pair> StartAsync(bool video)
        {
            TestServer server = TestServer.FromEnvironment();
            using var limit = new CancellationTokenSource(Patience);
            Phone a = await Phone.RegisterAsync(AccountOf(server, 0), MediaOptions.Custom, limit.Token);
            Phone b = await Phone.RegisterAsync(AccountOf(server, 1), MediaOptions.Synthetic, limit.Token);
            try
            {
                await using IAsyncEnumerator<Call> ringing = b.IncomingCalls.GetAsyncEnumerator(limit.Token);
                Task<Call> answerer = Task.Run(async () =>
                {
                    Assert.True(await ringing.MoveNextAsync());
                    ringing.Current.Answer(video);
                    return ringing.Current;
                });
                Call callA = await a.DialAsync(server.Users[1].User, video, limit.Token);
                Call callB = await answerer.WaitAsync(Patience);
                await callB.WaitConnectedAsync(limit.Token);
                return new Pair { A = a, B = b, CallA = callA, CallB = callB };
            }
            catch
            {
                await a.DisposeAsync();
                await b.DisposeAsync();
                throw;
            }
        }

        public async ValueTask DisposeAsync()
        {
            await A.DisposeAsync();
            await B.DisposeAsync();
        }
    }

    private static Account AccountOf(TestServer server, int index) =>
        new(server.Users[index].User, server.Users[index].Password, server.Host, server.Port);

    /// <summary>Pushes a solid red 1280x720 BGRA picture 15 times a second for <paramref name="duration"/>.</summary>
    private static async Task PushRedAsync(Phone phone, TimeSpan duration)
    {
        byte[] picture = new byte[1280 * 720 * 4];
        for (int i = 0; i < picture.Length; i += 4)
        {
            picture[i + 2] = 255; // B, G, R, A
            picture[i + 3] = 255;
        }
        var clock = Stopwatch.StartNew();
        for (int n = 0; clock.Elapsed < duration; n++)
        {
            phone.PushVideo(picture, PixelFormat.Bgra, 1280, 720, 1280 * 4);
            TimeSpan wait = TimeSpan.FromMilliseconds((n + 1) * 1000.0 / 15) - clock.Elapsed;
            if (wait > TimeSpan.Zero) await Task.Delay(wait);
        }
    }

    /// <summary>Pushes a 440 Hz sine of 48000 Hz, mono, in pieces of 20 ms, in real time, for <paramref name="duration"/>.</summary>
    private static async Task PushSineAsync(Phone phone, TimeSpan duration)
    {
        const int rate = 48000, piece = 960;
        var samples = new short[piece];
        long at = 0;
        var clock = Stopwatch.StartNew();
        for (int n = 0; clock.Elapsed < duration; n++)
        {
            for (int i = 0; i < piece; i++, at++) samples[i] = (short)(8000 * Math.Sin(2 * Math.PI * 440 * at / rate));
            phone.PushAudio(samples, rate, 1);
            TimeSpan wait = TimeSpan.FromMilliseconds((n + 1) * 20) - clock.Elapsed;
            if (wait > TimeSpan.Zero) await Task.Delay(wait);
        }
    }

    private static (int Width, int Height, double Red, double Green, double Blue) Describe(VideoFrame frame)
    {
        int width = frame.Width, height = frame.Height;
        byte[] rgba = new byte[width * height * 4];
        frame.CopyTo(rgba, PixelFormat.Rgba, width * 4);
        long red = 0, green = 0, blue = 0;
        for (int i = 0; i < rgba.Length; i += 4)
        {
            red += rgba[i];
            green += rgba[i + 1];
            blue += rgba[i + 2];
        }
        double pixels = width * height;
        return (width, height, red / pixels, green / pixels, blue / pixels);
    }

    [Fact]
    public async Task A_red_1280x720_picture_pushed_by_a_custom_phone_arrives_as_640x480_red()
    {
        await using Pair pair = await Pair.StartAsync(video: true);
        var seen = new List<(int Width, int Height, double Red, double Green, double Blue)>();
        using var limit = new CancellationTokenSource(Patience);
        Task reader = Task.Run(async () =>
        {
            try
            {
                await foreach (VideoFrame frame in pair.CallB.VideoFrames.WithCancellation(limit.Token))
                {
                    using (frame)
                    {
                        var looked = Describe(frame);
                        lock (seen) seen.Add(looked);
                    }
                }
            }
            catch (OperationCanceledException)
            {
            }
        });

        await PushRedAsync(pair.A, TimeSpan.FromSeconds(2));
        var clock = Stopwatch.StartNew();
        while (clock.Elapsed < TimeSpan.FromSeconds(5))
        {
            lock (seen) if (seen.Any(f => f.Red > 150 && f.Green < 100 && f.Blue < 100)) break;
            await Task.Delay(20);
        }
        limit.Cancel();
        await reader;

        lock (seen)
        {
            Assert.NotEmpty(seen);
            Assert.All(seen, f => Assert.Equal((640, 480), (f.Width, f.Height)));
            var red = seen.Where(f => f.Red > 150 && f.Green < 100 && f.Blue < 100).ToList();
            Assert.True(red.Count > 0, "no frame was red; the means of the first ones: " +
                string.Join(" ", seen.Take(5).Select(f => $"({f.Red:0},{f.Green:0},{f.Blue:0})")));
        }
    }

    private static int ZeroCrossings(ReadOnlySpan<short> samples)
    {
        int crossings = 0;
        for (int i = 1; i < samples.Length; i++)
        {
            if ((samples[i - 1] < 0) != (samples[i] < 0)) crossings++;
        }
        return crossings;
    }

    [Fact]
    public async Task A_440_Hz_sine_pushed_at_48000_Hz_arrives_as_a_440_Hz_tone()
    {
        await using Pair pair = await Pair.StartAsync(video: false);
        var frames = new List<AudioFrame>();
        using var limit = new CancellationTokenSource(Patience);
        Task reader = Task.Run(async () =>
        {
            try
            {
                await foreach (AudioFrame frame in pair.CallB.AudioFrames.WithCancellation(limit.Token))
                {
                    lock (frames) frames.Add(frame);
                }
            }
            catch (OperationCanceledException)
            {
            }
        });

        await PushSineAsync(pair.A, TimeSpan.FromSeconds(2));
        await Task.Delay(300);
        limit.Cancel();
        await reader;

        // The frames that carry the tone (the others are the silence before and after it); each is counted on its own.
        long crossings = 0, samples = 0;
        int loud = 0, rate = 0;
        lock (frames)
        {
            Assert.NotEmpty(frames);
            foreach (AudioFrame frame in frames)
            {
                ReadOnlySpan<short> s = frame.Samples.Span;
                short peak = 0;
                foreach (short x in s) peak = Math.Max(peak, Math.Abs(x));
                if (peak < 2000) continue;
                loud++;
                rate = frame.SampleRate;
                crossings += ZeroCrossings(s);
                samples += s.Length;
            }
        }
        Assert.True(loud >= 25, $"only {loud} of the frames carried a tone");
        Assert.Equal(48000, rate);
        double hertz = crossings / 2.0 / (samples / (double)rate);
        Assert.InRange(hertz, 420, 460);
    }

    [Fact]
    public async Task CopyTo_of_a_disposed_frame_throws_ObjectDisposedException_and_the_size_stays_readable()
    {
        await using Pair pair = await Pair.StartAsync(video: true);
        using var limit = new CancellationTokenSource(Patience);
        Task pushing = PushRedAsync(pair.A, TimeSpan.FromSeconds(2));
        VideoFrame frame = await FirstFrameAsync(pair.CallB, limit.Token);
        await pushing;

        var destination = new byte[640 * 480 * 4];
        frame.CopyTo(destination, PixelFormat.Bgra, 640 * 4); // alive: fine
        frame.Dispose();
        frame.Dispose(); // twice is harmless
        Assert.Throws<ObjectDisposedException>(() => frame.CopyTo(destination, PixelFormat.Bgra, 640 * 4));
        Assert.Equal((640, 480), (frame.Width, frame.Height));

        using VideoFrame live = await FirstFrameAsync(pair.CallB, limit.Token);
        Assert.Throws<ArgumentException>(() => live.CopyTo(new byte[100], PixelFormat.Rgba, 640 * 4)); // too small
        Assert.Throws<ArgumentException>(() => live.CopyTo(destination, PixelFormat.Rgba, 100)); // a stride under a row
        Assert.Throws<ArgumentOutOfRangeException>(() => live.CopyTo(destination, PixelFormat.Nv21, 640)); // the copy has no NV21
        live.CopyTo(destination, PixelFormat.I420, 640); // the other layouts the copy knows
        live.CopyTo(destination, PixelFormat.Nv12, 640);
    }

    private static async Task<VideoFrame> FirstFrameAsync(Call call, CancellationToken ct)
    {
        await foreach (VideoFrame frame in call.VideoFrames.WithCancellation(ct).ConfigureAwait(false)) return frame;
        throw new Xunit.Sdk.XunitException("the call ended before a picture arrived");
    }

    [Fact]
    public async Task Audio_nobody_reads_is_dropped_and_counted_and_what_is_kept_is_at_most_50_frames()
    {
        await using Pair pair = await Pair.StartAsync(video: false);
        await Task.Delay(TimeSpan.FromSeconds(3));
        long dropped = pair.CallB.AudioFramesDropped;
        Assert.True(dropped > 0, "no audio frame was dropped in 3 s");
        Assert.True(dropped >= 50, $"only {dropped} frames were dropped in 3 s (50 a second arrive, 50 are kept)");

        // What is kept is read at once; the reader waits for nothing else than the next frame.
        int kept = 0;
        using var brief = new CancellationTokenSource();
        brief.CancelAfter(TimeSpan.FromMilliseconds(5));
        try
        {
            await foreach (AudioFrame _ in pair.CallB.AudioFrames.WithCancellation(brief.Token))
            {
                kept++;
                if (kept > 60) break;
            }
        }
        catch (OperationCanceledException)
        {
        }
        Assert.InRange(kept, 1, 60);
    }

    [Fact]
    public async Task Pictures_nobody_reads_are_replaced_by_the_newest_and_every_frame_is_released_when_the_phones_stop()
    {
        long baseline = VideoFrame.Outstanding;
        await using (Pair pair = await Pair.StartAsync(video: true))
        {
            await PushRedAsync(pair.A, TimeSpan.FromSeconds(2));
            long held = VideoFrame.Outstanding - baseline;
            // About 30 pictures went each way; one is kept per call.
            Assert.InRange(held, 1, 2);
        }
        Assert.Equal(baseline, VideoFrame.Outstanding);
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    private static void TakeOneAndForget(Call call, Phone pusher)
    {
        using var limit = new CancellationTokenSource(Patience);
        Task pushing = PushRedAsync(pusher, TimeSpan.FromSeconds(1));
        VideoFrame frame = FirstFrameAsync(call, limit.Token).GetAwaiter().GetResult();
        Assert.True(frame.Width > 0);
        pushing.GetAwaiter().GetResult();
    }

    [Fact]
    public async Task A_frame_that_was_never_disposed_is_released_by_its_finalizer()
    {
        long baseline = VideoFrame.Outstanding;
        await using (Pair pair = await Pair.StartAsync(video: true))
        {
            await Task.Run(() => TakeOneAndForget(pair.CallB, pair.A));
        }
        var clock = Stopwatch.StartNew();
        while (VideoFrame.Outstanding != baseline && clock.Elapsed < TimeSpan.FromSeconds(10))
        {
            GC.Collect();
            GC.WaitForPendingFinalizers();
            await Task.Delay(20);
        }
        Assert.Equal(baseline, VideoFrame.Outstanding);
    }

    [Fact]
    public async Task A_push_the_buffer_cannot_hold_or_the_core_refuses_throws_PhoneException()
    {
        TestServer server = TestServer.FromEnvironment();
        using var limit = new CancellationTokenSource(Patience);
        await using Phone phone = await Phone.RegisterAsync(AccountOf(server, 0), MediaOptions.Custom, limit.Token);

        PhoneError Refused(Action push) => Assert.Throws<PhoneException>(push).Error;
        const int row = 1280 * 4;
        // Never reads past the buffer: one byte short of stride * (rows - 1) + one row.
        Assert.Equal(PhoneError.InvalidArgument, Refused(() => phone.PushVideo(new byte[row * 719 + row - 1], PixelFormat.Bgra, 1280, 720, row)));
        Assert.Equal(PhoneError.InvalidArgument, Refused(() => phone.PushVideo(new byte[row * 720], PixelFormat.Bgra, 1280, 720, row - 4)));
        Assert.Equal(PhoneError.InvalidArgument, Refused(() => phone.PushVideo(new byte[row * 720], PixelFormat.I420, 1280, 720, 1280)));
        Assert.Equal(PhoneError.InvalidArgument, Refused(() => phone.PushVideo(new byte[row * 720], PixelFormat.Bgra, 0, 720, row)));
        Assert.Equal(PhoneError.InvalidArgument, Refused(() => phone.PushAudio(new short[960], 48000, 0)));
        Assert.Equal(PhoneError.InvalidArgument, Refused(() => phone.PushAudio(new short[5], 48000, 2))); // half a frame
        Assert.Equal(PhoneError.Unsupported, Refused(() => phone.PushAudio(new short[960], 12345, 1)));
        Assert.Equal(PhoneError.Unsupported, Refused(() => phone.PushVideo(new byte[8 * 8 * 4], PixelFormat.Bgra, 8, 8, 32)));

        // Exactly stride * (rows - 1) + one row is enough (the last row has no padding).
        phone.PushVideo(new byte[(row + 64) * 719 + row], PixelFormat.Rgba, 1280, 720, row + 64);
        phone.PushAudio(new short[960], 48000, 1);
        phone.PushAudio(new short[1920], 44100, 2);

        // Three planes: I420, and NV12 with two.
        phone.PushVideo(PixelFormat.I420, 640, 480, new byte[640 * 480], 640, new byte[320 * 240], 320, new byte[320 * 240], 320);
        phone.PushVideo(PixelFormat.Nv12, 640, 480, new byte[640 * 480], 640, new byte[640 * 240], 640, ReadOnlySpan<byte>.Empty, 0, rotation: 90);
        Assert.Equal(PhoneError.InvalidArgument, Refused(() =>
            phone.PushVideo(PixelFormat.I420, 640, 480, new byte[640 * 480], 640, new byte[320 * 240 - 1], 320, new byte[320 * 240], 320)));

        phone.IsCameraEnabled = false;
        Assert.Equal(PhoneError.WrongState, Refused(() => phone.PushVideo(new byte[row * 720], PixelFormat.Bgra, 1280, 720, row)));
    }
}
