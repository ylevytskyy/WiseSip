// The .NET side of the live encrypted call of scripts/sdk-stages/srtp-dotnet.sh.
// Usage: EncryptedCall <user> <password> <host> <port> <ca.pem> <number> <sdes|dtls>
// 1. Without the CA file the server's certificate is refused.
// 2. The server's extension takes encrypted media only: an account with plain media gets no call.
// 3. With MediaEncryption.Required the call is answered; for 8 s it sends a 440 Hz tone and a picture, and must hear 880 Hz.
// Prints one line for each and "decoded=<n>", the pictures of the far end it decoded. Exit 0: all three hold.
using WiseSip;

if (args.Length != 7) throw new ArgumentException("usage: EncryptedCall <user> <password> <host> <port> <ca.pem> <number> <sdes|dtls>");
string number = args[5];
var account = new Account(args[0], args[1], args[2], int.Parse(args[3]), Transport.Tls)
{
    CaFile = args[4],
    MediaEncryption = MediaEncryption.Required,
    KeyExchange = args[6] switch { "sdes" => KeyExchange.Sdes, "dtls" => KeyExchange.Dtls, _ => throw new ArgumentException(args[6]) },
};
using var limit = new CancellationTokenSource(TimeSpan.FromSeconds(60));

try
{
    await using Phone trusting = await Phone.RegisterAsync(account with { CaFile = null }, MediaOptions.Synthetic, limit.Token);
    return Fail("registered with a server whose CA it does not know");
}
catch (RegistrationException e) when (e.Registration.Reason.Contains("certificate"))
{
    Console.WriteLine($"UNTRUSTED refused: {e.Registration.Reason}");
}

await using (Phone plain = await Phone.RegisterAsync(account with { MediaEncryption = MediaEncryption.Off }, MediaOptions.Synthetic, limit.Token))
{
    try
    {
        await plain.DialAsync(number, video: true, limit.Token);
        return Fail("a call with plain media was answered");
    }
    catch (CallFailedException e) when (e.End.SipStatus == 488)
    {
        Console.WriteLine("PLAIN refused: 488");
    }
}

await using Phone phone = await Phone.RegisterAsync(account, MediaOptions.Synthetic, limit.Token);
Call call = await phone.DialAsync(number, video: true, limit.Token);
Console.WriteLine($"ENCRYPTED call {call.State}");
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
call.HangUp();
await call.WaitEndedAsync(limit.Token);
await listening.WaitAsync(limit.Token);

double share = rate == 0 ? 0 : ToneShare(heard.Skip(rate).ToArray(), rate, 880); // the first second may hold the start of the stream
Console.WriteLine($"HEARD {heard.Count / Math.Max(rate, 1.0):0.0} s, 880 Hz in {share:P0} of it; rtp sent={stats.AudioRtpSent} received={stats.AudioRtpReceived}");
Console.WriteLine($"PICTURES decoded={stats.VideoFramesDecoded}");
return heard.Count >= 5 * rate && share > 0.8 ? 0 : Fail("the far end's tone was not heard");

static int Fail(string why)
{
    Console.WriteLine($"FAILED {why}");
    return 1;
}

// The share of the 20 ms blocks that hold a tone of this frequency: not silent, and at least 80 % of the block's power is at it.
static double ToneShare(short[] samples, int rate, double hz)
{
    int size = rate / 50, blocks = 0, held = 0;
    for (int start = 0; start + size <= samples.Length; start += size)
    {
        double re = 0, im = 0, power = 0;
        for (int n = 0; n < size; n++)
        {
            double x = samples[start + n], turn = 2 * Math.PI * hz * n / rate;
            re += x * Math.Cos(turn);
            im += x * Math.Sin(turn);
            power += x * x;
        }
        blocks++;
        if (power > size * 100.0 * 100.0 && 2 * (re * re + im * im) / size > 0.8 * power) held++;
    }
    return blocks == 0 ? 0 : (double)held / blocks;
}
