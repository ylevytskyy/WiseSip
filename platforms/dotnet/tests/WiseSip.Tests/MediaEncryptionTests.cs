using System.Net;
using System.Net.Sockets;
using WiseSip.Native;
using Xunit;

namespace WiseSip.Tests;

/// <summary>
/// The encryption of an account. It needs SIP over TLS: over another transport a phone that asks for it does not start, and says why.
/// It must never start with plain media instead.
/// </summary>
public sealed class MediaEncryptionTests
{
    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(15);

    /// <summary>A server that only listens: what reaches it was sent.</summary>
    private sealed class Silent : IDisposable
    {
        private readonly UdpClient _udp;
        private readonly TcpListener _tcp;

        /// <summary>
        /// Listens over TCP and UDP on one number. The system names a number that is free for TCP; where UDP may not have
        /// it (Windows keeps whole ranges of numbers, other ones for each), another number is tried.
        /// </summary>
        public Silent()
        {
            for (int left = 100; ; left--)
            {
                var tcp = new TcpListener(IPAddress.Loopback, 0);
                tcp.Start();
                int port = ((IPEndPoint)tcp.LocalEndpoint).Port;
                try
                {
                    _udp = new UdpClient(new IPEndPoint(IPAddress.Loopback, port));
                    (_tcp, Port) = (tcp, port);
                    return;
                }
                catch (SocketException) when (left > 0)
                {
                    tcp.Dispose();
                }
            }
        }

        public int Port { get; }

        public async Task<bool> HeardAsync()
        {
            for (int n = 0; n < 25; n++)
            {
                if (_udp.Available > 0 || _tcp.Pending()) return true;
                await Task.Delay(20);
            }
            return false;
        }

        public void Dispose()
        {
            _udp.Dispose();
            _tcp.Dispose();
        }
    }

    [Fact]
    public void An_account_that_names_neither_setting_is_Off_and_Sdes()
    {
        var account = new Account("1001", "pw", "pbx.test");

        Assert.Equal(MediaEncryption.Off, account.MediaEncryption);
        Assert.Equal(KeyExchange.Sdes, account.KeyExchange);
    }

    [Fact]
    public void The_settings_have_the_numbers_of_the_header()
    {
        Assert.Equal(NativeConstants.WS_MEDIA_ENCRYPTION_OFF, (int)MediaEncryption.Off);
        Assert.Equal(NativeConstants.WS_MEDIA_ENCRYPTION_OPTIONAL, (int)MediaEncryption.Optional);
        Assert.Equal(NativeConstants.WS_MEDIA_ENCRYPTION_REQUIRED, (int)MediaEncryption.Required);
        Assert.Equal(NativeConstants.WS_KEY_EXCHANGE_SDES, (int)KeyExchange.Sdes);
        Assert.Equal(NativeConstants.WS_KEY_EXCHANGE_DTLS, (int)KeyExchange.Dtls);
    }

    [Theory]
    [InlineData(MediaEncryption.Optional, KeyExchange.Sdes, Transport.Udp)]
    [InlineData(MediaEncryption.Optional, KeyExchange.Dtls, Transport.Tcp)]
    [InlineData(MediaEncryption.Required, KeyExchange.Sdes, Transport.Tcp)]
    [InlineData(MediaEncryption.Required, KeyExchange.Dtls, Transport.Udp)]
    [InlineData((MediaEncryption)9, KeyExchange.Sdes, Transport.Udp)]
    public async Task Encryption_is_refused_at_start_naming_TLS_and_nothing_is_sent(MediaEncryption encryption, KeyExchange keys, Transport transport)
    {
        using var server = new Silent();
        var account = new Account("1001", "pw", "127.0.0.1", server.Port, transport) { MediaEncryption = encryption, KeyExchange = keys };

        var made = Assert.Throws<PhoneException>(() => new Phone(account));
        var registered = await Assert.ThrowsAsync<PhoneException>(() => Phone.RegisterAsync(account).WaitAsync(Patience));

        Assert.All([made, registered], refusal =>
        {
            Assert.Equal(PhoneError.Unsupported, refusal.Error);
            Assert.Contains("TLS", refusal.Message);
        });
        Assert.False(await server.HeardAsync(), "the refused phone reached the server");
    }

    /// <summary>The INVITE a phone of <paramref name="encryption"/> over TLS sends for an audio call.</summary>
    private static async Task<string> OfferAsync(MediaEncryption encryption, KeyExchange keys)
    {
        using var server = new TlsRegistrar();
        var account = new Account("1001", "pw", "127.0.0.1", server.Port, Transport.Tls)
        {
            CaFile = server.CaFile, MediaEncryption = encryption, KeyExchange = keys,
        };
        await using Phone phone = await Phone.RegisterAsync(account, MediaOptions.Synthetic).WaitAsync(Patience);

        await Assert.ThrowsAsync<CallFailedException>(() => phone.DialAsync("1002", video: false).WaitAsync(Patience)); // the server refuses it

        return server.Requests.First(r => r.StartsWith("INVITE "));
    }

    [Fact]
    public async Task A_Required_phone_over_TLS_offers_encrypted_media_only()
    {
        string offer = await OfferAsync(MediaEncryption.Required, KeyExchange.Sdes);

        Assert.All(offer.Split("\r\n").Where(l => l.StartsWith("m=")), m => Assert.Contains(" RTP/SAVP ", m));
        Assert.Contains("a=crypto:", offer);
    }

    [Fact]
    public async Task An_Optional_phone_over_TLS_offers_keys()
    {
        string offer = await OfferAsync(MediaEncryption.Optional, KeyExchange.Sdes);

        Assert.Contains("a=crypto:", offer);
        Assert.DoesNotContain(" RTP/SAVP ", offer); // a far end that cannot encrypt may answer
    }

    [Fact]
    public async Task An_Off_phone_over_TLS_offers_plain_media()
    {
        string offer = await OfferAsync(MediaEncryption.Off, KeyExchange.Sdes);

        Assert.Contains(" RTP/AVP ", offer);
        Assert.DoesNotContain("a=crypto:", offer);
    }

    [Fact]
    public async Task A_Required_phone_that_names_Dtls_offers_a_handshake_and_no_keys()
    {
        string offer = await OfferAsync(MediaEncryption.Required, KeyExchange.Dtls);

        Assert.All(offer.Split("\r\n").Where(l => l.StartsWith("m=")), m => Assert.Contains(" UDP/TLS/RTP/SAVP ", m));
        Assert.Contains("a=fingerprint:sha-256 ", offer);
        Assert.DoesNotContain("a=crypto:", offer);
    }

    [Fact]
    public async Task An_Optional_phone_that_names_Dtls_offers_a_handshake()
    {
        string offer = await OfferAsync(MediaEncryption.Optional, KeyExchange.Dtls);

        Assert.Contains("a=fingerprint:sha-256 ", offer);
        Assert.DoesNotContain("a=crypto:", offer);
    }

    [Theory]
    [InlineData((MediaEncryption)9, KeyExchange.Sdes)]
    [InlineData((MediaEncryption)(-1), KeyExchange.Sdes)]
    [InlineData(MediaEncryption.Required, (KeyExchange)9)]
    public void An_unknown_value_is_refused_at_start_over_TLS_too(MediaEncryption encryption, KeyExchange keys)
    {
        using var server = new TlsRegistrar();
        var account = new Account("1001", "pw", "127.0.0.1", server.Port, Transport.Tls)
        {
            CaFile = server.CaFile, MediaEncryption = encryption, KeyExchange = keys,
        };

        var refusal = Assert.Throws<PhoneException>(() => new Phone(account));

        Assert.Equal(PhoneError.Unsupported, refusal.Error);
        Assert.Empty(server.Requests);
    }

    [Fact]
    public async Task Accounts_refuses_encryption_and_takes_the_same_account_with_Off()
    {
        TestServer server = TestServer.FromEnvironment();
        var account = new Account(server.Users[0].User, server.Users[0].Password, server.Host, server.Port) { MediaEncryption = MediaEncryption.Required };
        await using var accounts = new Accounts(MediaOptions.Synthetic);

        var refusal = Assert.Throws<PhoneException>(() => accounts.Add(account));

        Assert.Equal(PhoneError.Unsupported, refusal.Error);
        Assert.Contains("TLS", refusal.Message);
        Assert.Empty(accounts.Phones);
        Phone phone = accounts.Add(account with { MediaEncryption = MediaEncryption.Off });
        Assert.Equal(RegistrationState.Registered, (await phone.Settled.WaitAsync(Patience)).State);
    }

    [Fact]
    public async Task An_Off_account_that_names_Dtls_registers()
    {
        TestServer server = TestServer.FromEnvironment();
        using var limit = new CancellationTokenSource(Patience);
        var account = new Account(server.Users[0].User, server.Users[0].Password, server.Host, server.Port) { KeyExchange = KeyExchange.Dtls };

        await using Phone phone = await Phone.RegisterAsync(account, MediaOptions.Synthetic, limit.Token);

        Assert.Equal(RegistrationState.Registered, phone.Registration.State);
    }

    [Fact]
    public async Task An_unknown_key_exchange_is_refused()
    {
        using var server = new Silent();
        var account = new Account("1001", "pw", "127.0.0.1", server.Port) { KeyExchange = (KeyExchange)9 };

        var refusal = Assert.Throws<PhoneException>(() => new Phone(account));

        Assert.Equal(PhoneError.Unsupported, refusal.Error);
        Assert.False(await server.HeardAsync(), "the refused phone reached the server");
    }
}
