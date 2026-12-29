// The .NET side of the live relay-only call of scripts/sdk-stages/ice-dotnet.sh.
// Usage: IceCall <user> <password> <host> <port> <number> <TURN host> <TURN port> <TURN user> <TURN password> <heard.wav>
// For 8 s it sends a 440 Hz tone and a picture, and writes what it hears to the WAV file. Prints "STATS decoded=<n> audio=<n>": the
// pictures of the far end that it decoded and the packets of sound that it got. Exit 0: the call was answered and we hung up.
using System.Runtime.InteropServices;
using WiseSip;

if (args.Length != 10)
    throw new ArgumentException("usage: IceCall <user> <password> <host> <port> <number> <TURN host> <TURN port> <TURN user> <TURN password> <heard.wav>");
var account = new Account(args[0], args[1], args[2], int.Parse(args[3]))
{
    Ice = Ice.RelayOnly,
    IceServers = [new IceServer(IceServerKind.TurnUdp, args[5], int.Parse(args[6]), args[7], args[8])],
};
using var limit = new CancellationTokenSource(TimeSpan.FromSeconds(60));
await using Phone phone = await Phone.RegisterAsync(account, MediaOptions.Synthetic, limit.Token);
Call call = await phone.DialAsync(args[4], video: true, limit.Token);
Console.WriteLine($"CALL {call.State}");
var heard = new List<short>();
int rate = 0;
Task listening = Task.Run(async () =>
{
    await foreach (AudioFrame frame in call.AudioFrames)
    {
        rate = frame.SampleRate;
        heard.AddRange(frame.Samples.Span);
    }
});
await Task.Delay(TimeSpan.FromSeconds(8), limit.Token);
CallStats stats = await call.GetStatsAsync() ?? throw new InvalidOperationException("the call has no counters");
Console.WriteLine($"STATS decoded={stats.VideoFramesDecoded} audio={stats.AudioRtpReceived}");
Console.WriteLine($"PATHS {call.AudioPath} {call.VideoPath}");
call.HangUp();
CallEnd end = await call.WaitEndedAsync(limit.Token);
await listening.WaitAsync(limit.Token);
WriteWav(args[9], heard, rate);
Console.WriteLine($"ENDED {end.Kind}");
return end.Kind == CallEndKind.LocalHangup ? 0 : 1;

static void WriteWav(string path, List<short> samples, int rate)
{
    ReadOnlySpan<byte> sound = MemoryMarshal.AsBytes(CollectionsMarshal.AsSpan(samples));
    using var file = new BinaryWriter(File.Create(path));
    file.Write("RIFF"u8);
    file.Write(36 + sound.Length);
    file.Write("WAVEfmt "u8);
    file.Write(16);
    file.Write((short)1); // PCM
    file.Write((short)1); // mono
    file.Write(rate);
    file.Write(rate * 2);
    file.Write((short)2);
    file.Write((short)16);
    file.Write("data"u8);
    file.Write(sound.Length);
    file.Write(sound);
}
