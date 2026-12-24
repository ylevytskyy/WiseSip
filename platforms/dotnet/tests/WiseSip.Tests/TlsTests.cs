using WiseSip.Native;
using Xunit;

namespace WiseSip.Tests;

/// <summary>SIP over TLS: the transport, the CA file and the port of an account, against a TLS server with a CA of its own.</summary>
public sealed class TlsTests
{
    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(10);

    private static Account Over(TlsRegistrar server, string? caFile) =>
        new("1001", "pw", "127.0.0.1", server.Port, Transport.Tls) { CaFile = caFile };

    private static async Task<Registration> RefusedAsync(Account account) =>
        (await Assert.ThrowsAsync<RegistrationException>(() => Phone.RegisterAsync(account).WaitAsync(Patience))).Registration;

    [Fact]
    public void The_transports_have_the_numbers_of_the_header()
    {
        Assert.Equal(NativeConstants.WS_TRANSPORT_UDP, (int)Transport.Udp);
        Assert.Equal(NativeConstants.WS_TRANSPORT_TCP, (int)Transport.Tcp);
        Assert.Equal(NativeConstants.WS_TRANSPORT_TLS, (int)Transport.Tls);
    }

    [Theory]
    [InlineData(Transport.Udp, 5060)]
    [InlineData(Transport.Tcp, 5060)]
    [InlineData(Transport.Tls, 5061)]
    public void An_account_that_names_no_port_has_that_of_its_transport(Transport transport, int port)
    {
        var account = new Account("1001", "pw", "pbx.test", Transport: transport);

        Assert.Equal(port, account.Port);
        Assert.Equal(new Account("1001", "pw", "pbx.test", port, transport), account);
        Assert.Null(account.CaFile);
    }

    [Theory]
    [InlineData(Transport.Udp, 5061)]
    [InlineData(Transport.Tcp, 5070)]
    [InlineData(Transport.Tls, 5060)] // what an app built when 5060 was the constructor's default passes, too
    public void A_port_that_is_named_is_kept(Transport transport, int port) =>
        Assert.Equal(port, new Account("1001", "pw", "pbx.test", port, transport).Port);

    [Fact]
    public void A_copy_with_another_transport_keeps_its_port_and_0_asks_the_Core()
    {
        var account = new Account("1001", "pw", "pbx.test");

        Assert.Equal(5060, (account with { Transport = Transport.Tls }).Port);
        Assert.Equal(0, (account with { Transport = Transport.Tls, Port = 0 }).Port);
    }

    [Fact]
    public async Task A_phone_registers_over_TLS_with_the_CA_of_its_server()
    {
        using var server = new TlsRegistrar();

        await using Phone phone = await Phone.RegisterAsync(Over(server, server.CaFile)).WaitAsync(Patience);

        Assert.Equal(RegistrationState.Registered, phone.Registration.State);
        Assert.Contains(server.Requests, r => r.StartsWith("REGISTER ") && r.Contains("SIP/2.0/TLS"));
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)] // 0 set afterwards: the Core's own default
    public async Task An_account_over_TLS_that_names_no_port_registers_at_5061(bool zero)
    {
        using var server = new TlsRegistrar(5061);
        var account = new Account("1001", "pw", "127.0.0.1", Transport: Transport.Tls) { CaFile = server.CaFile };
        if (zero) account = account with { Port = 0 };

        await using Phone phone = await Phone.RegisterAsync(account).WaitAsync(Patience);

        Assert.Equal(RegistrationState.Registered, phone.Registration.State);
    }

    [Fact]
    public async Task Accounts_registers_a_phone_over_TLS()
    {
        using var server = new TlsRegistrar();
        await using var accounts = new Accounts(MediaOptions.Synthetic);

        Phone phone = accounts.Add(Over(server, server.CaFile));

        Assert.Equal(RegistrationState.Registered, (await phone.Settled.WaitAsync(Patience)).State);
    }

    [Theory]
    [InlineData(null)]
    [InlineData("")]
    public async Task A_server_whose_CA_the_system_does_not_know_is_refused_without_a_CA_file(string? none)
    {
        using var server = new TlsRegistrar();

        Registration refusal = await RefusedAsync(Over(server, none));

        Assert.Equal(RegistrationState.Failed, refusal.State);
        Assert.Contains("certificate", refusal.Reason);
        Assert.Empty(server.Requests);
    }

    [Fact]
    public async Task A_server_of_another_CA_is_refused()
    {
        using var server = new TlsRegistrar();

        Registration refusal = await RefusedAsync(Over(server, server.OtherCaFile));

        Assert.Equal(RegistrationState.Failed, refusal.State);
        Assert.Contains("certificate", refusal.Reason);
        Assert.Empty(server.Requests);
    }

    [Fact]
    public async Task A_CA_file_that_cannot_be_read_fails_the_registration()
    {
        using var server = new TlsRegistrar();

        Registration refusal = await RefusedAsync(Over(server, server.CaFile + ".missing"));

        Assert.Equal(RegistrationState.Failed, refusal.State);
        Assert.Contains("the CA file cannot", refusal.Reason);
        Assert.Empty(server.Requests);
    }
}
