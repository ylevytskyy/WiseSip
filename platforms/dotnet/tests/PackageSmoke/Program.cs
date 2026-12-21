using WiseSip;

// Reads the test server as the tests do: WISESIP_TEST_SERVER (host:port), WISESIP_TEST_USERS (user:password,...).
static string Env(string name) =>
    Environment.GetEnvironmentVariable(name) is { Length: > 0 } value ? value : throw new InvalidOperationException($"{name} is not set");

string server = Env("WISESIP_TEST_SERVER");
int colon = server.LastIndexOf(':');
string host = server[..colon];
int port = int.Parse(server[(colon + 1)..]);
string[][] users = Env("WISESIP_TEST_USERS").Split(',').Select(pair => pair.Split(':')).ToArray();
Account AccountOf(int index) => new(users[index][0], users[index][1], host, port);

using var limit = new CancellationTokenSource(TimeSpan.FromSeconds(30));
await using Phone caller = await Phone.RegisterAsync(AccountOf(0), MediaOptions.Synthetic, limit.Token);
await using Phone callee = await Phone.RegisterAsync(AccountOf(1), MediaOptions.Synthetic, limit.Token);

await using IAsyncEnumerator<Call> ringing = callee.IncomingCalls.GetAsyncEnumerator(limit.Token);
Task answerer = Task.Run(async () =>
{
    if (!await ringing.MoveNextAsync()) throw new InvalidOperationException("no call came in");
    ringing.Current.Answer();
}, limit.Token);

Call call = await caller.DialAsync(users[1][0], video: false, limit.Token);
await answerer.WaitAsync(limit.Token);
if (call.State != CallState.Active) throw new InvalidOperationException($"the call is {call.State}, not Active");
call.HangUp();
await call.WaitEndedAsync(limit.Token);
Console.WriteLine("SMOKE OK");
