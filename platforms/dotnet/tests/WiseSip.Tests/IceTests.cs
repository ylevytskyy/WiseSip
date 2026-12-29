using System.Net;
using System.Net.Sockets;
using WiseSip.Internal;
using WiseSip.Native;
using Xunit;

namespace WiseSip.Tests;

/// <summary>The ICE setting of an account and its servers, down to what a phone sends for them, and what a call says of its way.</summary>
public sealed class IceTests
{
    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(30);

    private static Account Of(Ice ice, int port, params IceServer[] servers) => new("7", "pw", "127.0.0.1", port) { Ice = ice, IceServers = servers };

    private static IceServer Turn(TurnServer server, string user, string password) => new(IceServerKind.TurnUdp, "127.0.0.1", server.Port, user, password);

    private static async Task<Phone> Registered(Account account)
    {
        using var limit = new CancellationTokenSource(Patience);
        return await Phone.RegisterAsync(account, MediaOptions.Custom, limit.Token);
    }

    private static Task<CallEnd> Called(Phone phone) => phone.StartCall("1003", video: false).WaitEndedAsync().WaitAsync(Patience);

    // ---- To the Core ------------------------------------------------------------------------------

    [Fact]
    public void Each_setting_and_each_kind_has_the_number_of_the_header()
    {
        Assert.Equal(new[] { NativeConstants.WS_ICE_OFF, NativeConstants.WS_ICE_ON, NativeConstants.WS_ICE_RELAY_ONLY },
            new[] { (int)Ice.Off, (int)Ice.On, (int)Ice.RelayOnly });
        Assert.Equal(new[] { NativeConstants.WS_ICE_SERVER_STUN, NativeConstants.WS_ICE_SERVER_TURN_UDP, NativeConstants.WS_ICE_SERVER_TURN_TCP, NativeConstants.WS_ICE_SERVER_TURN_TLS },
            new[] { (int)IceServerKind.Stun, (int)IceServerKind.TurnUdp, (int)IceServerKind.TurnTcp, (int)IceServerKind.TurnTls });
    }

    [Fact]
    public unsafe void The_servers_reach_the_library_field_by_field_in_their_order()
    {
        IceServer[] servers =
        [
            new(IceServerKind.Stun, "stun.test"),
            new(IceServerKind.TurnUdp, "192.0.2.1", 3479, "anna", "word-a"),
            new(IceServerKind.TurnTcp, "2001:db8::1", 443, "ben", "wörd-b"),
            new(IceServerKind.TurnTls, "turn.test", User: "cleo", Password: "word-c"),
        ];
        using var list = new NativeIceServers(servers);

        Assert.Equal(4, (int)list.Count);
        for (int n = 0; n < servers.Length; n++)
        {
            WsIceServer* native = list.List[n];
            Assert.Equal((uint)sizeof(WsIceServer), native->struct_size);
            Assert.Equal(0, native->reserved);
            static string? Text(byte* text) => System.Runtime.InteropServices.Marshal.PtrToStringUTF8((nint)text);
            Assert.Equal(servers[n], new IceServer((IceServerKind)native->kind, Text(native->host)!, native->port, Text(native->username)!, Text(native->password)!));
        }
    }

    [Fact]
    public void An_account_that_names_no_ice_is_off_without_servers()
    {
        var account = new Account("1001", "pw", "pbx.test");

        Assert.Equal(Ice.Off, account.Ice);
        Assert.Empty(account.IceServers);
        Assert.Equal(new Account("1001", "pw", "pbx.test"), account); // two accounts without servers are equal, as they were
    }

    [Fact]
    public void No_printed_text_has_the_password_of_a_server()
    {
        var server = new IceServer(IceServerKind.TurnTls, "turn.test", 443, "anna", "s3cret-word");
        Account account = Of(Ice.RelayOnly, 9, server);

        Assert.Equal("IceServer { Kind = TurnTls, Host = turn.test, Port = 443, User = anna }", server.ToString());
        Assert.DoesNotContain("s3cret-word", account.ToString());
        Assert.Contains("RelayOnly", account.ToString());
        // An error about a server does not have it either.
        foreach (IceServer bad in new[] { server with { Host = "turn:h" }, server with { Port = 70_000 }, server with { User = "" }, server with { Password = "s3cret-word\0" } })
        {
            var refused = Assert.Throws<PhoneException>(() => new Phone(Of(Ice.On, 9, bad)));
            Assert.DoesNotContain("s3cret-word", refused.ToString());
        }
    }

    // ---- What a phone sends -----------------------------------------------------------------------

    [Fact]
    public async Task A_call_offers_what_the_account_says()
    {
        using var server = new TurnServer("word", grants: true);
        var offered = new Dictionary<Ice, string[]>();
        foreach (Ice ice in Enum.GetValues<Ice>())
        {
            using var sip = new SipServer();
            await using Phone phone = await Registered(Of(ice, sip.Port, Turn(server, "anna", "word")));
            await Called(phone);
            string offer = Assert.Single(sip.Offers.Distinct());
            Assert.Equal(ice != Ice.Off, offer.Contains("a=ice-ufrag:"));
            offered[ice] = offer.Split("\r\n").Where(l => l.StartsWith("a=candidate:")).ToArray();
        }
        Assert.Empty(offered[Ice.Off]);
        Assert.Contains(offered[Ice.On], c => c.Contains(" typ host"));
        Assert.NotEmpty(offered[Ice.RelayOnly]);
        Assert.All(offered[Ice.RelayOnly], c => Assert.Contains($" {TurnServer.Relayed} typ relay", c));
    }

    [Fact]
    public async Task Every_server_is_asked_with_its_own_user_and_password()
    {
        using var sip = new SipServer();
        using TurnServer stun = new(""), a = new("word-a"), b = new("word-b");
        // The first is nobody's address, so whoever asks at the host of another asks nobody.
        await using Phone phone = await Registered(Of(Ice.On, sip.Port, new(IceServerKind.TurnUdp, "192.0.2.1", User: "nobody", Password: "word"),
            new(IceServerKind.Stun, "127.0.0.1", stun.Port), Turn(a, "anna", "word-a"), Turn(b, "ben", "word-b")));
        await Called(phone);

        Assert.Equal(new[] { new Asked("binding", null) }, stun.Requests.Distinct());
        Assert.Equal(new[] { "anna" }, a.Users);
        Assert.Equal(new[] { "ben" }, b.Users);
    }

    /// <summary>The first bytes that whoever connects sends.</summary>
    private static async Task<byte[]> FirstBytes(TcpListener listener)
    {
        using TcpClient client = await listener.AcceptTcpClientAsync().WaitAsync(Patience);
        var bytes = new byte[2];
        await client.GetStream().ReadExactlyAsync(bytes).AsTask().WaitAsync(Patience);
        return bytes;
    }

    [Fact]
    public async Task A_server_over_TCP_and_one_over_TLS_are_asked_that_way()
    {
        using var sip = new SipServer();
        using var ca = new TlsRegistrar(); // only for its CA file: a container may have no certificates of its own
        using TcpListener tcp = new(IPAddress.Loopback, 0), tls = new(IPAddress.Loopback, 0);
        tcp.Start();
        tls.Start();
        IceServer Over(IceServerKind kind, TcpListener listener) => new(kind, "127.0.0.1", ((IPEndPoint)listener.LocalEndpoint).Port, "anna", "word");
        Account account = Of(Ice.On, sip.Port, Over(IceServerKind.TurnTcp, tcp), Over(IceServerKind.TurnTls, tls)) with { CaFile = ca.CaFile };
        await using Phone phone = await Registered(account);
        Task<byte[]> overTcp = FirstBytes(tcp), overTls = FirstBytes(tls);
        await Called(phone);

        Assert.Equal(new byte[] { 0x00, 0x03 }, await overTcp); // an Allocate request, in the clear
        Assert.Equal(new byte[] { 0x16, 0x03 }, await overTls); // a TLS handshake
    }

    [Fact]
    public async Task The_CA_file_counts_for_a_server_over_TLS_when_SIP_does_not_use_TLS()
    {
        using var sip = new SipServer();
        async Task<Registration> With(IceServerKind kind)
        {
            Account account = Of(Ice.On, sip.Port, new IceServer(kind, "127.0.0.1", 9, "anna", "word")) with { CaFile = "/nowhere/ca.pem" };
            await using var phone = new Phone(account, MediaOptions.Custom);
            return await phone.Settled.WaitAsync(Patience);
        }

        Registration refusal = await With(IceServerKind.TurnTls);
        Assert.Equal(RegistrationState.Failed, refusal.State);
        Assert.Contains("the CA file cannot", refusal.Reason);
        Assert.Equal(RegistrationState.Registered, (await With(IceServerKind.TurnTcp)).State);
    }

    [Fact]
    public async Task The_phones_of_an_Accounts_have_the_ice_of_their_own_account()
    {
        using TurnServer server = new("word", grants: true);
        using SipServer with = new(), without = new();
        await using var accounts = new Accounts();
        Phone one = accounts.Add(Of(Ice.RelayOnly, with.Port, Turn(server, "anna", "word")));
        Phone two = accounts.Add(new Account("8", "pw", "127.0.0.1", without.Port));
        foreach (Phone phone in new[] { one, two })
        {
            Assert.Equal(RegistrationState.Registered, (await phone.Settled.WaitAsync(Patience)).State);
            await Called(phone);
        }

        Assert.Contains($" {TurnServer.Relayed} typ relay", Assert.Single(with.Offers.Distinct()));
        Assert.DoesNotContain("a=candidate:", Assert.Single(without.Offers.Distinct()));
    }

    // ---- Another list -----------------------------------------------------------------------------

    [Fact]
    public async Task A_new_list_is_for_the_calls_after_it()
    {
        using var sip = new SipServer();
        using var server = new TurnServer("new", grants: true);
        Account account = Of(Ice.RelayOnly, sip.Port, Turn(server, "anna", "old"));
        await using Phone phone = await Registered(account);

        // Without a relay a phone that may use nothing else calls nobody.
        Assert.Equal(CallEndKind.Media, (await Called(phone)).Kind);
        Assert.Equal(new string?[] { null }, server.Users);
        Assert.Empty(sip.Offers);

        phone.SetIceServers([Turn(server, "ben", "new")]);
        server.Requests.Clear();
        Assert.Equal(CallEndKind.Busy, (await Called(phone)).Kind);
        Assert.Equal(new[] { "ben" }, server.Users);
        Assert.NotEmpty(sip.Offers);
        Assert.Same(account, phone.Account);

        phone.SetIceServers([]);
        server.Requests.Clear();
        Assert.Equal(CallEndKind.Media, (await Called(phone)).Kind);
        Assert.Empty(server.Requests);

        await phone.StopAsync();
        Assert.Equal(PhoneError.Stopped, Assert.Throws<PhoneException>(() => phone.SetIceServers([])).Error);
    }

    [Fact]
    public async Task A_list_that_cannot_be_is_refused_and_changes_nothing()
    {
        static IceServer[] One(string host = "h", int port = 0, string user = "u", string password = "p", IceServerKind kind = IceServerKind.TurnUdp) =>
            [new(kind, host, port, user, password)];
        (IceServer[] Servers, PhoneError Error)[] bad =
        [
            (One("turn:h"), PhoneError.InvalidArgument),
            (One(""), PhoneError.InvalidArgument),
            (One(null!), PhoneError.InvalidArgument),
            (One("h\0"), PhoneError.InvalidArgument),
            (One(user: "u\0"), PhoneError.InvalidArgument),
            (One(password: "p\0"), PhoneError.InvalidArgument),
            (One(port: 65_536), PhoneError.InvalidArgument),
            (One(port: -1), PhoneError.InvalidArgument),
            (One(user: ""), PhoneError.InvalidArgument),
            (One(password: ""), PhoneError.InvalidArgument),
            ([null!], PhoneError.InvalidArgument),
            (One(kind: (IceServerKind)9), PhoneError.Unsupported),
            ([new(IceServerKind.Stun, "a"), new(IceServerKind.Stun, "b")], PhoneError.Unsupported),
        ];
        using var sip = new SipServer();
        using var server = new TurnServer("word");
        await using Phone phone = await Registered(Of(Ice.RelayOnly, sip.Port, Turn(server, "anna", "word")));
        foreach ((IceServer[] servers, PhoneError error) in bad)
        {
            Assert.Equal((servers, error), (servers, Assert.Throws<PhoneException>(() => phone.SetIceServers(servers)).Error));
            foreach (Ice ice in new[] { Ice.Off, Ice.On })
            {
                Assert.Equal((servers, error), (servers, Assert.Throws<PhoneException>(() => new Phone(Of(ice, sip.Port, servers))).Error));
            }
        }
        Assert.Throws<ArgumentNullException>(() => phone.SetIceServers(null!));
        Assert.Throws<ArgumentNullException>(() => new Phone(Of(Ice.On, sip.Port) with { IceServers = null! }));

        await Called(phone);
        Assert.Equal(new[] { "anna" }, server.Users);
    }

    [Fact]
    public void A_setting_the_library_does_not_know_starts_no_phone()
    {
        Assert.Equal(PhoneError.Unsupported, Assert.Throws<PhoneException>(() => new Phone(Of((Ice)7, 9))).Error);
    }

    // ---- The way of the media ---------------------------------------------------------------------

    [Theory]
    [InlineData(NativeConstants.WS_CHANGE_ICE_INTERRUPTED, NativeConstants.WS_STREAM_AUDIO, CoreChange.IceInterrupted, CoreStream.Audio)]
    [InlineData(NativeConstants.WS_CHANGE_ICE_FAILED, NativeConstants.WS_STREAM_VIDEO, CoreChange.IceFailed, CoreStream.Video)]
    [InlineData(NativeConstants.WS_CHANGE_ICE_RESTORED, NativeConstants.WS_STREAM_VIDEO, CoreChange.IceRestored, CoreStream.Video)]
    internal unsafe void The_Cores_word_on_a_way_is_copied_with_its_stream(int change, int stream, CoreChange copied, CoreStream of)
    {
        var registration = new WsRegistration { struct_size = (uint)sizeof(WsRegistration), state = 2, expires_s = 300 };
        var call = new WsCallInfo { struct_size = (uint)sizeof(WsCallInfo), id = 7, direction = 1, state = 4 };
        var ev = new WsEvent { struct_size = (uint)sizeof(WsEvent), kind = 2, change = change, ice_stream = stream, registration = &registration, call = &call };

        CoreEvent copy = CoreBridge.Copy(&ev);

        Assert.Equal((copied, of, 7ul), (copy.Change, copy.Stream, copy.Call!.Id));
    }

    [Fact]
    public async Task A_call_shows_the_way_of_each_stream()
    {
        var core = new FakeCore();
        // Made without xunit's context, which runs what it is given on several threads: so the notices come in their order.
        await using Phone phone = await Task.Run(() => new Phone(core, MediaOptions.Custom));
        CallSnapshot active = FakeCore.Answered(FakeCore.Outgoing(1));
        core.SendCall(CoreChange.Created, FakeCore.Outgoing(1));
        core.SendCall(CoreChange.Answered, active);
        await Until(() => phone.ActiveCall is { State: CallState.Active });
        Call call = phone.ActiveCall!;
        var told = new List<string>();
        call.PropertyChanged += (_, e) => { lock (told) told.Add(e.PropertyName!); };

        // Each: what the Core says, then what the call shows of the audio and of the video, and what it raises.
        (CoreChange Change, CoreStream Stream, MediaPath Audio, MediaPath Video, string? Raised)[] steps =
        [
            (CoreChange.IceInterrupted, CoreStream.Audio, MediaPath.Interrupted, MediaPath.Normal, nameof(Call.AudioPath)),
            (CoreChange.IceFailed, CoreStream.Video, MediaPath.Interrupted, MediaPath.Failed, nameof(Call.VideoPath)),
            (CoreChange.IceFailed, CoreStream.Video, MediaPath.Interrupted, MediaPath.Failed, null),
            (CoreChange.IceRestored, (CoreStream)9, MediaPath.Interrupted, MediaPath.Failed, null), // a stream this package does not know
            (CoreChange.IceRestored, CoreStream.Audio, MediaPath.Normal, MediaPath.Failed, nameof(Call.AudioPath)),
            (CoreChange.IceRestored, CoreStream.Video, MediaPath.Normal, MediaPath.Normal, nameof(Call.VideoPath)),
        ];
        Assert.Equal((MediaPath.Normal, MediaPath.Normal), (call.AudioPath, call.VideoPath));
        int number = 0;
        foreach (var step in steps)
        {
            core.SendCall(step.Change, active, stream: step.Stream);
            // Another change after it: the way stays, and once this one is told, so is the step.
            bool held = ++number % 2 == 1;
            core.SendCall(held ? CoreChange.Held : CoreChange.Resumed, active = active with { Held = held });
            await Until(() => { lock (told) return told.Contains(nameof(Call.IsOnHold)); });
            lock (told)
            {
                Assert.Equal((number, step.Audio, step.Video), (number, call.AudioPath, call.VideoPath));
                Assert.Equal(step.Raised is null ? [nameof(Call.IsOnHold)] : new[] { step.Raised, nameof(Call.IsOnHold) }, told);
                told.Clear();
            }
        }
        Assert.Equal(CallState.Active, call.State);
    }

    /// <summary>It takes the 15 s that the Core gives a call to find its way.</summary>
    [Fact]
    public async Task A_way_that_is_not_found_is_shown()
    {
        using var silent = new UdpServer(_ => null);
        using var sip = new SipServer(SipServer.AnswerWithIce(silent.Port));
        await using Phone phone = await Registered(Of(Ice.On, sip.Port));
        Call call = phone.StartCall("1003", video: false);
        await call.WaitConnectedAsync().WaitAsync(Patience);
        Assert.Equal(MediaPath.Normal, call.AudioPath);

        await Until(() => call.AudioPath != MediaPath.Normal);
        Assert.Equal((MediaPath.Failed, MediaPath.Normal, CallState.Active), (call.AudioPath, call.VideoPath, call.State));
    }

    private static async Task Until(Func<bool> holds)
    {
        var wait = System.Diagnostics.Stopwatch.StartNew();
        while (!holds())
        {
            Assert.True(wait.Elapsed < Patience, "it did not come in time");
            await Task.Delay(5);
        }
    }
}
