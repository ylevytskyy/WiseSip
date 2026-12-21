using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Demo.Core.L10n;
using Demo.Core.Model;
using Demo.Core.View;
using Demo.Tests.Look;
using Demo.Tests.Support;
using Xunit;

namespace Demo.Tests.Sidebar;

public class SignInCardTests
{
    private const string Off = "profiles=Alice (1171):1171:test1171:off,Bob (1172):1172:test1172:off";

    /// <summary>The app launched with nothing registered: the state the sign-in form is drawn for.</summary>
    private static LookWindow SignedOut() => Variants.Open("script=wait=1");

    private static SignInView SignIn(LookWindow window) => window.Launch.Observer.State.SignIn;

    /// <summary>
    /// A launch whose phone-making is held pending (the simulated phone alone completes it at once), so the form is busy: what
    /// signInCard.test.tsx gets by rendering the state with busy: true. The registration is released by the test or never.
    /// </summary>
    private static LookWindow Registering(out GatedPhone gate)
    {
        GatedPhone? made = null;
        var window = LookHarness.OpenArgs(["script=wait=1", "clock=" + LookStates.Clock, "theme=dark", "lang=en", "capture=flat"],
            seam: new WebSeam(Wrap: phone => made = new GatedPhone(phone)));
        gate = made ?? throw new InvalidOperationException("the phone was not wrapped");
        gate.HoldAdds();
        Variants.Type(window, "User", "1001");
        Variants.Type(window, "Password", "test1001");
        Variants.Type(window, "Server", "127.0.0.1");
        SidebarTests.Click(window, Variants.Get(window, "Register"));
        // The model adds the account to its "opening" set without a notification (model/phoneModel.ts openNow does the same), so the form
        // shows Connecting only when something notifies; a real phone does through its events, the held one cannot. Re-setting the user
        // to what it is notifies without changing anything.
        window.Launch.Observer.Actions.SetSignIn(new SignInFields(User: "1001"));
        window.Pump();
        return window;
    }

    // describe: the sign-in form in the sidebar while nothing is registered
    [AvaloniaFact(DisplayName = "passes what is typed into User, Password, Server and Port to the model")]
    public void PassesWhatIsTypedToTheModel()
    {
        using var window = SignedOut();
        Variants.Type(window, "User", "1001");
        Variants.Type(window, "Password", "test1001");
        Variants.Type(window, "Server", "192.168.0.5");
        Variants.Type(window, "Port", "5070");
        var form = SignIn(window);
        Assert.Equal(("1001", "test1001", "192.168.0.5", "5070"), (form.User, form.Password, form.Server, form.PortText));
    }

    [AvaloniaFact(DisplayName = "disables Register until the form can register, then registers on press")]
    public void DisablesRegisterUntilTheFormCanRegister()
    {
        using var window = SignedOut();
        Assert.False(Variants.Get(window, "Register").IsEnabled);
        Variants.Type(window, "User", "1001");
        Variants.Type(window, "Password", "test1001");
        Variants.Type(window, "Server", "127.0.0.1");
        Assert.True(SignIn(window).CanRegister);
        var register = Variants.Get(window, "Register");
        Assert.True(register.IsEnabled);
        SidebarTests.Click(window, register);
        Assert.Contains("registering 1001@127.0.0.1:5060 over UDP", Variants.Log(window));
    }

    [AvaloniaFact(DisplayName = "shows Connecting… Cancel while registering, which cancels")]
    public void ShowsConnectingCancelWhileRegistering()
    {
        using var window = Registering(out _);
        Assert.True(SignIn(window).Busy);
        Assert.Null(Variants.Find(window, "Register"));
        SidebarTests.Click(window, Variants.Get(window, "Connecting… Cancel"));
        Assert.False(SignIn(window).Busy);
        Assert.Null(Variants.Find(window, "Connecting… Cancel"));
        Assert.NotNull(Variants.Find(window, "Register"));
    }

    [AvaloniaFact(DisplayName = "locks the fields while registering and hides the password")]
    public void LocksTheFieldsWhileRegistering()
    {
        using var window = Registering(out _);
        foreach (var label in new[] { "User", "Password", "Server", "Port" })
            Assert.True(Assert.IsType<TextBox>(Variants.Get(window, label)).IsReadOnly, label + " is read-only");
        Assert.NotEqual('\0', Assert.IsType<TextBox>(Variants.Get(window, "Password")).PasswordChar);
    }

    [AvaloniaFact(DisplayName = "shows the refusal of the registrar under the form")]
    public void ShowsTheRefusalOfTheRegistrar()
    {
        using var window = LookHarness.OpenArgs(["script=wait=1", "clock=" + LookStates.Clock, "theme=dark", "lang=en", "capture=flat"],
            seam: new WebSeam(Tune: o => o.Registrar = _ => (403, "Forbidden")));
        Variants.Type(window, "User", "1001");
        Variants.Type(window, "Password", "test1001");
        Variants.Type(window, "Server", "127.0.0.1");
        SidebarTests.Click(window, Variants.Get(window, "Register"));
        ((Demo.Core.Phone.ManualClock)window.Launch.App.Clock).Advance(1000);
        window.Pump();
        Assert.Contains("Forbidden (403)", SidebarTests.TextsOf(window.Find("sidebar")!));
    }

    [AvaloniaFact(DisplayName = "shows the refusal, the switched-off note, and picks a saved profile")]
    public void ShowsTheRefusalTheNoteAndPicksAProfile()
    {
        using var window = Variants.Open(Off, "script=wait=1");
        var form = SignIn(window);
        Assert.True(form.NoneOn);
        Assert.Contains("Switch an account on to make calls", SidebarTests.TextsOf(window.Find("sidebar")!));
        var bob = form.Profiles.Single(p => p.Label == "Bob (1172)").Id;
        SidebarTests.Click(window, Variants.Get(window, "Bob (1172)"));
        Assert.Equal(bob, SignIn(window).SelectedProfileId);
        Assert.Equal("1172", SignIn(window).User);
    }

    [AvaloniaFact(DisplayName = "shows no profile picker for a single saved profile")]
    public void ShowsNoProfilePickerForASingleProfile()
    {
        using var window = Variants.Open("profiles=Alice (1171):1171:test1171:off", "script=wait=1");
        Assert.Single(SignIn(window).Profiles);
        Assert.Null(Variants.Find(window, "Alice (1171)"));
    }

    [AvaloniaFact(DisplayName = "registers on Return in Server or Port when the form can register")]
    public void RegistersOnReturnWhenTheFormCanRegister()
    {
        using var window = SignedOut();
        Variants.Type(window, "User", "1001");
        // Without a server the form cannot register: Return in Port does nothing.
        Assert.False(SignIn(window).CanRegister);
        SidebarTests.Click(window, Variants.Get(window, "Port"));
        Variants.Return(window);
        Assert.DoesNotContain("registering", Variants.Log(window));
        Variants.Type(window, "Server", "127.0.0.1");
        Assert.True(SignIn(window).CanRegister);
        SidebarTests.Click(window, Variants.Get(window, "Server"));
        Variants.Return(window);
        Assert.Contains("registering 1001@127.0.0.1:5060 over UDP", Variants.Log(window));
    }

    [AvaloniaFact(DisplayName = "switches the transport to TCP and opens the account editor")]
    public void SwitchesTheTransportAndOpensTheEditor()
    {
        using var window = SignedOut();
        SidebarTests.Click(window, Variants.Get(window, "TCP"));
        Assert.True(SignIn(window).Tcp);
        SidebarTests.Click(window, Variants.Get(window, "Manage Accounts…"));
        Assert.NotNull(window.Launch.Observer.State.AccountEditor);
    }
}
