using Demo.Core.Tests.Support;
using Demo.Core.View;
using Xunit;

namespace Demo.Core.Tests.Model;

// Port of platforms/expo/wise_sip_demo/src/model/__tests__/signIn.test.ts.
// describe: the sign-in form (shown while nothing is registered, driven through the views' actions)
public class SignInTests
{
    [Fact(DisplayName = "registers the account typed into the form when Register is pressed")]
    public async Task RegistersTypedAccount()
    {
        var rig = await EditorRig.MakeEditorRig(new EditorRigOptions { Synthetic = false });
        var actions = rig.Model.Actions;
        actions.SetSignIn(new SignInFields(User: "1001", Password: "test1001", Server: "127.0.0.1", PortText: "5070"));
        var form = rig.View().SignIn;
        Assert.Equal(("1001", "test1001", "127.0.0.1", "5070", true), (form.User, form.Password, form.Server, form.PortText, form.CanRegister));
        actions.Register();
        await rig.Advance(0);
        await rig.Advance(300);
        Assert.True(rig.View().IsRegistered);
        Assert.Equal(
            Dump.Of(new[] { new object[] { "1001", "127.0.0.1", 5070, "registered" } }),
            Dump.Of(rig.View().Accounts.Select(a => new object[] { a.User, a.Domain, a.Port, a.Registration is Demo.Core.Kit.RegistrationState.Registered ? "registered" : "other" })));
    }

    [Fact(DisplayName = "tells the views about every edit of the form, the transport included")]
    public async Task TellsViewsAboutEdits()
    {
        var rig = await EditorRig.MakeEditorRig(new EditorRigOptions { Synthetic = false });
        var told = 0;
        rig.Model.Subscribe(() => told += 1);
        rig.Model.Actions.SetSignIn(new SignInFields(User: "1001"));
        rig.Model.Actions.SetSignIn(new SignInFields(Tcp: true));
        Assert.Equal(2, told);
        var form = rig.View().SignIn;
        Assert.Equal(("1001", true), (form.User, form.Tcp));
    }

    [Fact(DisplayName = "shows the registrar refusal under the form and stays signed out")]
    public async Task ShowsRegistrarRefusal()
    {
        var rig = await EditorRig.MakeEditorRig(new EditorRigOptions { Synthetic = false, Registrar = _ => (403, "Forbidden") });
        rig.Model.Actions.SetSignIn(new SignInFields(User: "1001", Password: "wrong", Server: "127.0.0.1", PortText: "5070"));
        rig.Model.Actions.Register();
        await rig.Advance(0);
        await rig.Advance(300);
        Assert.False(rig.View().IsRegistered);
        Assert.Equal("Forbidden (403)", rig.View().SignIn.Failure);
        Assert.False(rig.View().SignIn.Busy);
    }

    [Fact(DisplayName = "offers the saved profiles, says none is switched on, and fills the form from the one picked")]
    public async Task OffersSavedProfiles()
    {
        var rig = await EditorRig.MakeEditorRig(new EditorRigOptions
        {
            Synthetic = false,
            Profiles = [d => d with { Label = "Alice (1171)", User = "1171" }, d => d with { Label = "Bob (1172)", User = "1172", Password = "bobpw" }],
        });
        var bob = rig.Store.Profiles.First(p => p.User == "1172").Id;
        Assert.Equal(["Alice (1171)", "Bob (1172)"], rig.View().SignIn.Profiles.Select(p => p.Label).ToArray());
        Assert.True(rig.View().SignIn.NoneOn);
        rig.Model.Actions.SelectSignInProfile(bob);
        await rig.Advance(0);
        var form = rig.View().SignIn;
        Assert.Equal(("1172", "127.0.0.1", "5070", "bobpw", bob), (form.User, form.Server, form.PortText, form.Password, form.SelectedProfileId));
    }

    [Fact(DisplayName = "cancels a registration that is still connecting")]
    public async Task CancelsRegistration()
    {
        var rig = await EditorRig.MakeEditorRig(new EditorRigOptions { Synthetic = false });
        rig.Model.Actions.SetSignIn(new SignInFields(User: "1001", Password: "test1001", Server: "127.0.0.1", PortText: "5070"));
        rig.Model.Actions.Register();
        await rig.Advance(0);
        rig.Model.Actions.CancelRegister();
        await rig.Advance(300);
        Assert.False(rig.View().SignIn.Busy);
        Assert.False(rig.View().IsRegistered);
        Assert.Empty(rig.View().Accounts);
    }
}
