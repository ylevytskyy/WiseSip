using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Demo.Core.View;
using Demo.Tests.Look;
using Xunit;

namespace Demo.Tests.Sidebar;

public class DialerTests
{
    private const string Profiles = "profiles=" + LookStates.EditorProfiles;

    private static LookWindow TwoAccounts() => Variants.Open("accounts=1001:test1001,1002:test1002", "script=wait=3");

    // describe: the Call from picker of the dialer (Swift DialerView Picker)
    [AvaloniaFact(DisplayName = "lists the accounts on a press and calls from the one chosen")]
    public void ListsAccountsAndCallsFromTheChosenOne()
    {
        using var window = TwoAccounts();
        var accounts = window.Launch.Observer.State.Accounts;
        Assert.Equal(["1001@127.0.0.1", "1002@127.0.0.1"], accounts.Select(a => a.Label).ToArray());
        Assert.Null(Variants.Find(window, "1002@127.0.0.1"));
        SidebarTests.Click(window, Variants.Get(window, "Call from"));
        SidebarTests.Click(window, Variants.Get(window, "1002@127.0.0.1"));
        Assert.Equal(accounts[1].Id, window.Launch.Observer.State.Dialer.FromAccountId);
        Assert.Null(Variants.Find(window, "1002@127.0.0.1"));
    }

    [AvaloniaFact(DisplayName = "forgets an open list when an account goes away, so it does not reopen when one comes back")]
    public void ForgetsAnOpenListWhenAnAccountGoesAway()
    {
        using var window = Variants.Open(Profiles, "editor=1", "script=wait=3");
        var state = window.Launch.Observer.State;
        Assert.Equal(2, state.Accounts.Count);
        var bob = state.AccountEditor!.Profiles.Single(p => p.Label == "Bob (1172)").Id;
        var actions = window.Launch.Observer.Actions;
        // The editor sheet only gave the profile ids; it covers the sidebar (and holds a "Bob (1172)" button of its own), so close it before pressing there.
        actions.CloseAccountEditor();
        window.Pump();
        SidebarTests.Click(window, Variants.Get(window, "Call from"));
        Assert.NotNull(Variants.Find(window, "Bob (1172)"));
        actions.SetRegister(bob, false);
        window.Pump();
        Assert.Single(window.Launch.Observer.State.Accounts);
        Assert.Null(Variants.Find(window, "Call from"));
        actions.SetRegister(bob, true);
        window.Pump();
        Assert.Equal(2, window.Launch.Observer.State.Accounts.Count);
        Assert.Null(Variants.Find(window, "Bob (1172)"));
        Assert.False(window.Find("dial-from-list")?.IsEffectivelyVisible ?? false);
    }

    // describe: Call from picks the account the next call goes out from (dial-from.spec.ts)
    [AvaloniaFact(DisplayName = "Call from picks the account the next call goes out from")]
    public void CallFromPicksTheAccountTheNextCallGoesOutFrom()
    {
        using var window = TwoAccounts();
        SidebarTests.Click(window, Variants.Get(window, "Call from"));
        var list = window.Find("dial-from-list") ?? throw new InvalidOperationException("no dial-from-list");
        Assert.True(list.IsEffectivelyVisible);
        SidebarTests.Click(window, SidebarTests.Named(window, "1002@127.0.0.1"));
        Assert.False(list.IsEffectivelyVisible);
        Assert.Contains("1002@127.0.0.1", SidebarTests.TextsOf(Variants.Get(window, "Call from")));
        foreach (var key in new[] { "1", "0", "0", "4" }) SidebarTests.Click(window, SidebarTests.Named(window, key));
        SidebarTests.Click(window, Variants.Get(window, "Video call"));
        Assert.Contains("1002: calling 1004 (video)", Variants.Log(window));
    }

    // describe: the number line of the dialer (Swift DialerView TextField)
    [AvaloniaFact(DisplayName = "passes a typed SIP address to the model")]
    public void PassesATypedSipAddressToTheModel()
    {
        using var window = Variants.Open("accounts=1001:test1001", "script=wait=3");
        Variants.Type(window, "Number or SIP address", "alice@example.com");
        Assert.Equal("alice@example.com", window.Launch.Observer.State.Dialer.Target);
        Assert.Equal("alice@example.com", Assert.IsType<TextBox>(Variants.Get(window, "Number or SIP address")).Text);
    }

    [AvaloniaFact(DisplayName = "places a video call on Return")]
    public void PlacesAVideoCallOnReturn()
    {
        using var window = Variants.Open("accounts=1001:test1001", "script=wait=3");
        Variants.Type(window, "Number or SIP address", "1003");
        Assert.Empty(window.Launch.Observer.State.Call.Rows);
        Variants.Return(window);
        Assert.Contains("1001: calling 1003 (video)", Variants.Log(window));
    }

    // describe: the number line takes typing, a SIP address too, and Return calls (dial-target.spec.ts)
    [AvaloniaFact(DisplayName = "the number line takes typing, a SIP address too, and Return calls")]
    public void TheNumberLineTakesTypingAndReturnCalls()
    {
        using var window = Variants.Open("accounts=1001:test1001", "script=wait=2");
        Variants.Type(window, "Number or SIP address", "alice@example.com");
        Assert.Equal("alice@example.com", Assert.IsType<TextBox>(Variants.Get(window, "Number or SIP address")).Text);
        Variants.Type(window, "Number or SIP address", "");
        Variants.Type(window, "Number or SIP address", "1003");
        Variants.Return(window);
        Assert.Contains("1001: calling 1003 (video)", Variants.Log(window));
    }
}
