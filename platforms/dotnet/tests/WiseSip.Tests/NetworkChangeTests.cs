using Xunit;

namespace WiseSip.Tests;

/// <summary>A device that changes its network, down to the registration that a phone sends from there.</summary>
public sealed class NetworkChangeTests
{
    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(30);

    private static async Task<Phone> Registered(SipServer sip, bool follows)
    {
        using var limit = new CancellationTokenSource(Patience);
        var account = new Account("7", "pw", "127.0.0.1", sip.Port) { FollowsNetworkChanges = follows };
        return await Phone.RegisterAsync(account, MediaOptions.Custom, limit.Token);
    }

    [Fact]
    public async Task A_phone_that_follows_the_device_registers_from_the_other_network()
    {
        using var sip = new SipServer();
        await using Phone phone = await Registered(sip, follows: true);
        string before = sip.Contacts.Last();
        phone.NetworkChanged();

        using var limit = new CancellationTokenSource(Patience);
        while (sip.Contacts.Last() == before) await Task.Delay(20, limit.Token);
        Assert.Equal(RegistrationState.Registered, phone.Registration.State);
        await phone.StopAsync();
        Assert.Equal(PhoneError.Stopped, Assert.Throws<PhoneException>(phone.NetworkChanged).Error);
    }

    [Fact]
    public async Task A_phone_that_does_not_is_not_moved()
    {
        Assert.False(new Account("7", "pw", "h").FollowsNetworkChanges);
        using var sip = new SipServer();
        await using Phone phone = await Registered(sip, follows: false);
        Assert.Equal(PhoneError.WrongState, Assert.Throws<PhoneException>(phone.NetworkChanged).Error);
    }
}
