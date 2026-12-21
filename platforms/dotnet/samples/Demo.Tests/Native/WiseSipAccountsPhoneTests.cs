using Demo.Core.Phone;
using Xunit;
using Sdk = WiseSip;

namespace Demo.Tests.Native;

[Trait("Category", "Native")]
public class WiseSipAccountsPhoneTests
{
    [Fact(DisplayName = "the native library loads and an Accounts on synthetic media can be made and disposed")]
    public async Task LibraryLoads()
    {
        NativeSupport.RequireMac();
        try
        {
            await using var accounts = new Sdk.Accounts(Sdk.MediaOptions.Synthetic);
        }
        catch (Exception e)
        {
            Assert.Fail("the native library did not load; build it: scripts/build-dotnet-native-macos.sh (" + e.GetType().Name + ")");
        }
    }

    [Fact(DisplayName = "adding 1004 on the PBX gives a Registered event within 10 s and Stop returns no error")]
    public async Task RegistersAndStops()
    {
        NativeSupport.RequireMac();
        var phone = NativeSupport.NewPhone();
        var events = new NativeSupport.Events(phone);
        await phone.CreateAccounts(new AccountsOptions(MediaMode.Synthetic));
        var id = await phone.Add(NativeSupport.Fake("1004"));
        Assert.Equal("1004@127.0.0.1", id);
        await events.Next<PhoneEvent.RegistrationEvent>(e => e.Account == id && e.Registration is Registration.Registered, 10, "Registered of 1004");
        Assert.Equal(["1004"], (await phone.List()).Select(a => a.User).ToArray());
        Assert.Null(await phone.Stop());
    }

    [Fact(DisplayName = "a second CreateAccounts after Stop makes a new working Accounts")]
    public async Task SecondCreateAfterStop()
    {
        NativeSupport.RequireMac();
        var phone = NativeSupport.NewPhone();
        var events = new NativeSupport.Events(phone);
        await phone.CreateAccounts(new AccountsOptions(MediaMode.Synthetic));
        Assert.Null(await phone.Stop());
        await phone.CreateAccounts(new AccountsOptions(MediaMode.Automatic));
        var id = await phone.Add(NativeSupport.Fake("1004"));
        await events.Next<PhoneEvent.RegistrationEvent>(e => e.Account == id && e.Registration is Registration.Registered, 10, "Registered of 1004 after a restart");
        Assert.Null(await phone.Stop());
    }

    [Fact(DisplayName = "adding an account before CreateAccounts is refused as Stopped")]
    public async Task AddBeforeCreateIsRefused()
    {
        NativeSupport.RequireMac();
        var phone = NativeSupport.NewPhone();
        var e = await Assert.ThrowsAsync<PhoneException>(() => phone.Add(NativeSupport.Fake("1004")));
        Assert.Equal(PhoneError.Stopped, e.Error);
    }

    [Fact(DisplayName = "a listener that throws does not end the event reader")]
    public async Task ThrowingListenerKeepsReader()
    {
        NativeSupport.RequireMac();
        var phone = NativeSupport.NewPhone();
        Exception? fault = null;
        phone.Fault += x => fault = x;
        phone.Subscribe(_ => throw new InvalidOperationException("listener"));
        var events = new NativeSupport.Events(phone);
        await phone.CreateAccounts(new AccountsOptions(MediaMode.Synthetic));
        var id = await phone.Add(NativeSupport.Fake("1004"));
        await events.Next<PhoneEvent.RegistrationEvent>(e => e.Account == id && e.Registration is Registration.Registered, 10, "Registered after a throwing listener");
        Assert.True(fault is InvalidOperationException, "the fault was reported");
        Assert.Null(await phone.Stop());
    }
}
