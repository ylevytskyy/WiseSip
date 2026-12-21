using System.Collections.Concurrent;
using System.Net;
using System.Net.Sockets;
using System.Text;
using System.Threading.Channels;
using WiseSip.Internal;
using WiseSip.Tests.Conformance;
using WiseSip.Windows;
using Xunit;

namespace WiseSip.Tests;

/// <summary>What a far end is given around the end of a call, on the real library: R15 (nothing old), R16 (an end stops the media first) and R17.</summary>
public sealed partial class AccountsTests
{
    // What is fed before and after the moment that a test is about differs, so what reaches the far end says when it was fed.
    private const int EarlierHz = 1000, LaterHz = 1700;
    private const byte EarlierLuma = 60, LaterLuma = 200;

    private static short[] Tone(int hz, int samples, long at = 0) =>
        Enumerable.Range(0, samples).Select(n => (short)(8000 * Math.Sin(2 * Math.PI * hz * (at + n) / 8000))).ToArray();

    private static readonly byte[] GreyChroma = Enumerable.Repeat((byte)128, 640 * 480 / 2).ToArray();

    private static byte[] Plane(byte luma) => Enumerable.Repeat(luma, 640 * 480).ToArray();

    /// <summary>Keeps all the sound and the brightness of every picture that a far end's call is given, from now on.</summary>
    private sealed class FarTape
    {
        private readonly object _gate = new();
        private readonly List<short> _samples = new();
        private readonly List<byte> _lumas = new();
        private int _rate;

        public FarTape(Call call)
        {
            CallMedia media = call.Owner.MediaFor(call.Id);
            ChannelReader<AudioFrame> audio = FarEar.Reader<AudioFrame>(media, "_audio");
            ChannelReader<VideoFrame> video = FarEar.Reader<VideoFrame>(media, "_video");
            new Thread(() =>
            {
                var pixels = new byte[640 * 480 * 3 / 2];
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
                        using (picture) picture.CopyTo(pixels, PixelFormat.I420, 640);
                        lock (_gate) _lumas.Add(pixels[(240 * 640) + 320]);
                    }
                    Thread.Sleep(2);
                }
            }) { IsBackground = true }.Start();
        }

        /// <summary>How many pieces of 50 ms have the tone.</summary>
        public int Heard(int hz)
        {
            lock (_gate)
            {
                int piece = _rate / 20, count = 0;
                short[] all = _samples.ToArray();
                for (int at = 0; piece > 0 && at + piece <= all.Length; at += piece)
                {
                    if (ScenarioRunner.Goertzel.Power(all.AsSpan(at, piece), hz, _rate) > ScenarioRunner.Goertzel.TonePresent / 4) count++;
                }
                return count;
            }
        }

        /// <summary>How many pictures are nearer to this brightness than to the other one.</summary>
        public int Seen(byte luma)
        {
            lock (_gate) return _lumas.Count(l => l > (EarlierLuma + LaterLuma) / 2 == (luma == LaterLuma));
        }
    }

    /// <summary>A registrar and proxy as the test proxy, which can lose every BYE and every answer to one.</summary>
    private sealed class ByeLosingProxy : IDisposable
    {
        private readonly UdpClient _socket = new(new IPEndPoint(IPAddress.Loopback, 0));
        private readonly ConcurrentDictionary<string, IPEndPoint> _routes = new();
        public volatile bool Losing;
        public int Lost;

        public Account User(string user) => new(user, "x", "127.0.0.1", ((IPEndPoint)_socket.Client.LocalEndPoint!).Port);

        public ByeLosingProxy() => new Thread(() =>
        {
            var from = new IPEndPoint(IPAddress.Any, 0);
            try
            {
                while (true)
                {
                    byte[] bytes = _socket.Receive(ref from);
                    string[] lines = Encoding.UTF8.GetString(bytes).Split("\r\n");
                    string? Header(string name) => lines.FirstOrDefault(l => l.StartsWith(name + ":", StringComparison.OrdinalIgnoreCase));
                    if (Header("CSeq") is not { } cseq) continue;
                    if (Losing && cseq.EndsWith("BYE", StringComparison.Ordinal))
                    {
                        Interlocked.Increment(ref Lost);
                    }
                    else if (lines[0].StartsWith("SIP/2.0", StringComparison.Ordinal))
                    {
                        string via = Header("Via")!.Split(' ', StringSplitOptions.RemoveEmptyEntries)[^1].Split(';')[0];
                        _socket.Send(bytes, bytes.Length, IPEndPoint.Parse(via));
                    }
                    else if (lines[0].StartsWith("REGISTER", StringComparison.Ordinal))
                    {
                        _routes[UserOf(Header("To")!)] = from;
                        byte[] ok = Encoding.UTF8.GetBytes(string.Join("\r\n", new[] { "SIP/2.0 200 OK" }
                            .Concat(lines.Where(l => l.StartsWith("Via:", StringComparison.OrdinalIgnoreCase)))
                            .Concat(new[] { Header("From")!, Header("To") + ";tag=r", Header("Call-ID")!, cseq, "Expires: 300", "Content-Length: 0", "", "" })));
                        _socket.Send(ok, ok.Length, from);
                    }
                    else if (_routes.TryGetValue(UserOf(lines[0]), out IPEndPoint? to))
                    {
                        _socket.Send(bytes, bytes.Length, to);
                    }
                }
            }
            catch (Exception e) when (e is SocketException or ObjectDisposedException)
            {
                // Disposed.
            }
        }) { IsBackground = true }.Start();

        private static string UserOf(string line) => line.Split("sip:")[1].Split('@')[0];

        public void Dispose() => _socket.Dispose();
    }

    /// <summary>A microphone or a camera that feeds on whatever it is told, and does not close before <paramref name="release"/>.</summary>
    private sealed class HungDevice(Hold release, int every, Action<long> feed) : IAudioDriver, ICameraDriver, IDisposable
    {
        private volatile bool _over;
        private Thread? _thread;
        public long Fed;
        public int Closing;

        public Task StartAsync(bool microphone, CancellationToken cancellationToken = default) => StartAsync(cancellationToken);

        public Task StartAsync(CancellationToken cancellationToken = default)
        {
            _thread = new Thread(() =>
            {
                for (; !_over; Thread.Sleep(every))
                {
                    feed(Fed);
                    Interlocked.Increment(ref Fed);
                }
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
    [InlineData("hang-up")]
    [InlineData("remove")]
    [InlineData("stop")]
    public async Task R16_with_hung_devices_that_feed_on_and_a_BYE_that_is_never_answered_the_far_end_is_given_nothing_from_after_the_command(string how)
    {
        using var proxy = new ByeLosingProxy();
        await using Phone far = await Phone.RegisterAsync(proxy.User("2002"), MediaOptions.Synthetic).WaitAsync(Patience);
        await using var rig = new RealRig(media: MediaOptions.Custom);
        using var release = new Hold();
        BridgeMedia? media = null;
        bool later = false;
        byte[] earlierPicture = Plane(EarlierLuma), laterPicture = Plane(LaterLuma);
        using var microphone = new HungDevice(release, 18, n => media?.OnMicrophone(Tone(Volatile.Read(ref later) ? LaterHz : EarlierHz, 160, n * 160), 8000, 1));
        using var camera = new HungDevice(release, 33, _ =>
            media?.OnPicture(PixelFormat.Nv12, 640, 480, Volatile.Read(ref later) ? laterPicture : earlierPicture, 640, GreyChroma, 640, 0));
        media = new BridgeMedia(microphone, rig.Accounts, MediaOptions.Automatic, camera);

        Phone phone = await Task.Run(() => rig.Accounts.Add(proxy.User("2001")));
        Assert.Equal(RegistrationState.Registered, (await phone.Settled.WaitAsync(Patience)).State);
        Call call = rig.Accounts.StartCall(phone.Account!, "2002");
        await WaitFor(() => far.IncomingCall is not null, "the far end rings");
        Call heard = far.IncomingCall!;
        var tape = new FarTape(heard);
        heard.Answer(true);
        await call.WaitConnectedAsync().WaitAsync(Patience);
        await WaitFor(() => tape.Heard(EarlierHz) >= 10 && tape.Seen(EarlierLuma) >= 5, "the far end hears and sees the devices");
        proxy.Losing = true;

        Task ended = Task.CompletedTask;
        if (how == "hang-up") call.HangUp();
        else ended = how == "stop" ? rig.Accounts.StopAsync() : rig.Accounts.RemoveAsync(phone.Account!);
        Volatile.Write(ref later, true); // it has returned (a stop and a removal: they have been asked for)
        (long sounds, long pictures) = (Interlocked.Read(ref microphone.Fed), Interlocked.Read(ref camera.Fed));
        await Task.Delay(200); // packets that were sent before are read by then
        CallStats before = far.Core.GetStats(heard.Id);
        await Task.Delay(2800); // the BYE is waited for for 2 s
        CallStats after = far.Core.GetStats(heard.Id);
        (int tones, int seen) = (tape.Heard(LaterHz), tape.Seen(LaterLuma));
        await ended.WaitAsync(Patience);

        Assert.True(Volatile.Read(ref proxy.Lost) > 0, "no BYE was lost");
        Assert.Equal(CallState.Active, heard.State); // it was told of no end: it would have heard and seen all
        Assert.True(Interlocked.Read(ref microphone.Fed) > sounds + 50 && Interlocked.Read(ref camera.Fed) > pictures + 20, "the devices did not feed on");
        Assert.Equal((1, 1), (microphone.Closing, camera.Closing));
        (ulong audio, ulong video) = (after.AudioRtpReceived - before.AudioRtpReceived, after.VideoRtpReceived - before.VideoRtpReceived);
        Assert.True((tones, seen, audio, video) == (0, 0, 0UL, 0UL),
            $"GIVEN {how}: fed after the command: {tones} pieces of sound, {seen} pictures; RTP from 200 ms after it: {audio} audio, {video} video");
    }

    [Theory]
    [InlineData("a plain phone", "after the end", 8970)]
    [InlineData("a plain phone", "while the next rings", 8973)]
    [InlineData("accounts", "after the end", 8976)]
    [InlineData("accounts", "while the next rings", 8979)]
    public async Task R15_a_picture_and_sound_pushed_between_two_calls_never_reach_the_next_far_end(string what, string when, int user)
    {
        await using var rig = new RealRig(media: MediaOptions.Custom);
        Account own = RealRig.User($"{user}");
        await using Phone? plain = what == "accounts" ? null : await Phone.RegisterAsync(own, MediaOptions.Custom).WaitAsync(Patience);
        Phone phone = plain ?? await Task.Run(() => rig.Accounts.Add(own));
        Assert.Equal(RegistrationState.Registered, (await phone.Settled.WaitAsync(Patience)).State);
        Phone first = await rig.FarEnd($"{user + 1}", video: true);
        await using Phone second = await Phone.RegisterAsync(RealRig.User($"{user + 2}"), MediaOptions.Synthetic).WaitAsync(Patience);
        byte[] earlierPicture = Plane(EarlierLuma), laterPicture = Plane(LaterLuma);
        void Push(int hz, byte[] picture, int samples)
        {
            if (plain is null) rig.Accounts.PushAudio(Tone(hz, samples), 8000, 1);
            else plain.PushAudio(Tone(hz, samples), 8000, 1);
            phone.PushVideo(PixelFormat.Nv12, 640, 480, picture, 640, GreyChroma, 640, default, 0);
        }

        Call old = phone.StartCall($"{user + 1}");
        await old.WaitConnectedAsync().WaitAsync(Patience);
        var firstTape = new FarTape(first.Calls.Single());
        await Until(() =>
        {
            Push(LaterHz, laterPicture, 160);
            return Task.FromResult(firstTape.Heard(LaterHz) >= 5 && firstTape.Seen(LaterLuma) >= 3);
        }, "the first far end hears and sees what is pushed");
        old.HangUp();
        await old.WaitEndedAsync().WaitAsync(Patience);

        if (when == "after the end") Push(EarlierHz, earlierPicture, 1600);
        Call next = phone.StartCall($"{user + 2}");
        await WaitFor(() => second.IncomingCall is not null, "the next far end rings");
        if (when != "after the end") Push(EarlierHz, earlierPicture, 1600);
        var tape = new FarTape(second.IncomingCall!);
        await Task.Delay(300);
        second.IncomingCall!.Answer(true);
        await next.WaitConnectedAsync().WaitAsync(Patience);
        await Task.Delay(1500);
        (int, int, int, int) given = (tape.Heard(EarlierHz), tape.Seen(EarlierLuma), tape.Heard(LaterHz), tape.Seen(LaterLuma));
        await Until(() =>
        {
            Push(LaterHz, laterPicture, 160);
            return Task.FromResult(tape.Heard(LaterHz) >= 5 && tape.Seen(LaterLuma) >= 3);
        }, "the next far end hears and sees what is pushed in its call");

        Assert.True(given == (0, 0, 0, 0), $"GIVEN {what}, {when}: (pieces of sound, pictures) pushed between the calls, then of the first call: {given}");
    }

    /// <summary>A device that does nothing by itself: the test gives what it captures.</summary>
    private sealed class QuietDevice : IAudioDriver, ICameraDriver
    {
        public int Starts;

        public Task StartAsync(bool microphone, CancellationToken cancellationToken = default) => StartAsync(cancellationToken);

        public Task StartAsync(CancellationToken cancellationToken = default)
        {
            Interlocked.Increment(ref Starts);
            return Task.CompletedTask;
        }

        public void Stop() { }
        public void Play(ReadOnlyMemory<short> samples, int sampleRate) { }
    }

    [Theory]
    [InlineData("in its driver", 8982)]
    [InlineData("in its push", 8985)]
    public async Task R15_a_microphone_buffer_that_stalls_through_the_next_call_blocks_no_command_and_one_of_an_earlier_run_does_not_reach_it(string where, int user)
    {
        await using var rig = new RealRig(media: MediaOptions.Custom);
        using var stall = new Stall();
        var device = new QuietDevice();
        DeviceInput input = new();
        var media = new BridgeMedia(device, rig.Accounts, MediaOptions.Automatic, null, input, new DeviceInput());
        await rig.FarEnd($"{user + 1}");
        await using Phone second = await Phone.RegisterAsync(RealRig.User($"{user + 2}"), MediaOptions.Synthetic).WaitAsync(Patience);
        (Phone phone, Call old) = await rig.Call($"{user}", $"{user + 1}");
        await WaitFor(() => device.Starts == 1, "the microphone starts");
        await media.IdleAsync();
        DeviceInput.Item mark = input.Take(); // its callback begins
        if (where == "in its push") rig.Spy.BeforePush = stall.Here;
        Task item = Task.Factory.StartNew(
            () =>
            {
                if (where == "in its driver") stall.Here();
                media.OnMicrophone(mark, Tone(EarlierHz, 1600), 8000, 1);
            }, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);
        Assert.True(stall.Reached(Patience), "the buffer did not come");

        await Task.Run(old.HangUp).WaitAsync(Patience);
        await old.WaitEndedAsync().WaitAsync(Patience);
        Task<Call> dial = Task.Run(() => phone.StartCall($"{user + 2}", false));
        bool blocked = await Task.WhenAny(dial, Task.Delay(TimeSpan.FromSeconds(5))) != dial;
        if (blocked) stall.Release();
        Assert.False(blocked, "the dial waits for the buffer");
        await WaitFor(() => second.IncomingCall is not null, "the next far end rings");
        var heard = new FarTape(second.IncomingCall!);
        second.IncomingCall!.Answer(false);
        await (await dial).WaitConnectedAsync().WaitAsync(Patience);
        if (where == "in its driver") await WaitFor(() => device.Starts == 2 && input.Run != 0, "the next run");
        stall.Release();
        await item.WaitAsync(Patience);
        await WaitFor(() => device.Starts == 2 && input.Run != 0, "the next run");
        await Task.Delay(1000);
        int earlier = heard.Heard(EarlierHz);
        await WaitFor(() =>
        {
            media.OnMicrophone(Tone(LaterHz, 160), 8000, 1);
            return heard.Heard(LaterHz) >= 5;
        }, "the next far end hears its own call's microphone");

        // One that is in its push through the whole redial may go out in the next call (documented): nothing is asked of it.
        if (where == "in its driver") Assert.True(earlier == 0, $"GIVEN the next far end heard {earlier} pieces of a buffer of an earlier run");
    }

    [Theory]
    [InlineData("focus", 8740)]
    [InlineData("merge", 8744)]
    [InlineData("unmute", 8748)]
    [InlineData("unmute of a plain phone", 8752)]
    public async Task R18_with_a_backlog_of_the_microphone_a_far_end_hears_nothing_from_before_the_command_that_lets_it_hear(string command, int user)
    {
        await using var rig = new RealRig(media: MediaOptions.Custom);
        bool isPlain = command == "unmute of a plain phone";
        Phone far = await rig.FarEnd($"{user + 1}");
        await using Phone? plain = isPlain ? await Phone.RegisterAsync(RealRig.User($"{user}"), MediaOptions.Custom).WaitAsync(Patience) : null;
        (Phone phone, Call call) = plain is null ? await rig.Call($"{user}", $"{user + 1}") : (plain, await plain.DialAsync($"{user + 1}", false).WaitAsync(Patience));
        var tape = new FarTape(far.Calls.Single());
        Call? other = null;
        FarTape? otherTape = null;
        if (command is "focus" or "merge")
        {
            Phone otherFar = await rig.FarEnd($"{user + 3}");
            (_, other) = await rig.Call($"{user + 2}", $"{user + 3}");
            otherTape = new FarTape(otherFar.Calls.Single());
            await WaitFor(() => (call.Mode, other.Mode) == (LegMode.Held, LegMode.Private), "the second call holds the first");
        }
        else
        {
            if (!isPlain) await WaitFor(() => call.Mode == LegMode.Private, "the call is private");
            phone.IsMuted = true;
        }
        await Task.Delay(500); // what is played is steady, and the queue is empty
        void Push(int hz, int samples)
        {
            if (plain is null) rig.Accounts.PushAudio(Tone(hz, samples), 8000, 1);
            else plain.PushAudio(Tone(hz, samples), 8000, 1);
        }

        Push(EarlierHz, 1600); // 200 ms, which the Core sends in as much time
        if (command == "focus") rig.Accounts.Focus(call);
        else if (command == "merge") rig.Accounts.Merge(new[] { call, other! });
        else phone.IsMuted = false;
        for (int n = 0; n < 50; n++)
        {
            Push(LaterHz, 160);
            await Task.Delay(20);
        }
        await WaitFor(() =>
        {
            Push(LaterHz, 160);
            return tape.Heard(LaterHz) >= 5;
        }, "the far end hears what is pushed after the command");

        Assert.True(tape.Heard(EarlierHz) == 0, $"GIVEN {command}: the far end heard {tape.Heard(EarlierHz)} pieces from before it");
        if (command == "merge") Assert.True(otherTape!.Heard(EarlierHz) > 0, "the call that could hear the microphone already was cut");
    }
}
