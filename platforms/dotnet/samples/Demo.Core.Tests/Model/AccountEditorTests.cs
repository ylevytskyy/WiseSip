using Demo.Core.Kit;
using Demo.Core.Model;
using Demo.Core.Tests.Support;
using Demo.Core.View;
using Xunit;

namespace Demo.Core.Tests.Model;

// Port of platforms/expo/wise_sip_demo/src/model/__tests__/accountEditor.test.ts.
public class AccountEditorTests
{
    private const string A = "1171@127.0.0.1";
    private const string B = "1172@127.0.0.1";

    private static Task<EditorRigInstance> Two() => EditorRig.MakeEditorRig(new EditorRigOptions
    {
        Profiles = [d => d with { Label = "Alice (1171)", User = "1171" }, d => d with { Label = "Bob (1172)", User = "1172" }],
    });

    private static Task<EditorRigInstance> TwoWith(ISecretStore secrets) => EditorRig.MakeEditorRig(new EditorRigOptions
    {
        Secrets = secrets,
        Profiles = [d => d with { Label = "Alice (1171)", User = "1171" }, d => d with { Label = "Bob (1172)", User = "1172" }],
    });

    private static string IdOf(EditorRigInstance rig, string user) => rig.Store.Profiles.First(p => p.User == user).Id;

    /// <summary>Switches a profile on and lets its registration finish.</summary>
    private static async Task SwitchOn(EditorRigInstance rig, string id)
    {
        await rig.Model.SetRegister(true, id);
        await rig.Advance(0);
        await rig.Advance(300);
    }

    private static List<string> Lines(EditorRigInstance rig) => rig.View().Log.Select(e => e.Text).ToList();

    private static ToastView Toast(string key, string symbol) => new(key, [], symbol);

    private static string[] LaunchFlags => ["--user", "1001", "--password", "pw", "--server", "127.0.0.1"];

    /// <summary>A storage whose writes fail once Broken is set (TS: an object whose setItem throws 'disk full').</summary>
    private sealed class BreakableStorage : MemoryStorage
    {
        public bool Broken { get; set; }

        public override async Task SetItem(string key, string value)
        {
            await Task.CompletedTask;
            if (Broken) throw new InvalidOperationException("disk full");
            await base.SetItem(key, value);
        }
    }

    // describe: the register switch of a profile
    [Fact(DisplayName = "registers a profile switched on: saved as on, a phone made, Online once the registrar answers")]
    public async Task RegistersProfileSwitchedOn()
    {
        var rig = await Two();
        var id = IdOf(rig, "1171");
        Assert.Equal(new RegistrationState.Idle(), rig.Model.Registration(id));
        await rig.Model.SetRegister(true, id);
        await rig.Advance(0);
        Assert.True(rig.Store.IsSwitchedOn(id));
        await rig.Advance(300);
        Assert.Equal(new RegistrationState.Registered(3599), rig.Model.Registration(id));
        Assert.Equal(Dump.Of(new[] { new[] { A, "Alice (1171)" } }), Dump.Of(rig.View().Accounts.Select(a => new[] { a.Id, a.Label })));
        Assert.Contains("registering 1171@127.0.0.1:5070 over UDP", Lines(rig));
    }

    [Fact(DisplayName = "shows a profile whose phone is not made yet as registering")]
    public async Task ShowsRegistering()
    {
        // NOT-1:1 in form (accountEditor.test.ts:32): the TS reads "phone not made yet" while the password read is pending, which a
        // microtask makes true. C# runs the read inline, so the rig's secret store holds the read pending by hand.
        var gate = new GatedSecretStore(new InMemorySecretStore());
        var rig = await TwoWith(gate);
        var id = IdOf(rig, "1171");
        gate.Hold();
        await rig.Model.SetRegister(true, id);
        Assert.Equal(new RegistrationState.Registering(), rig.Model.Registration(id));
        await gate.Release();
        await rig.Advance(0);
        await rig.Advance(300);
        Assert.Equal(new RegistrationState.Registered(3599), rig.Model.Registration(id));
    }

    [Fact(DisplayName = "unregisters a profile switched off: saved as off, its phone gone, the line logged")]
    public async Task UnregistersSwitchedOff()
    {
        var rig = await Two();
        var id = IdOf(rig, "1171");
        await SwitchOn(rig, id);
        await rig.Model.SetRegister(false, id);
        await rig.Advance(0);
        Assert.False(rig.Store.IsSwitchedOn(id));
        Assert.Equal(new RegistrationState.Idle(), rig.Model.Registration(id));
        Assert.Empty(rig.View().Accounts);
        Assert.Equal("unregistering 1171@127.0.0.1", Lines(rig).Last());
    }

    [Fact(DisplayName = "keeps the other profiles registered when one is switched off")]
    public async Task KeepsOthersRegistered()
    {
        var rig = await Two();
        await rig.Model.SetRegister(true, IdOf(rig, "1171"));
        await SwitchOn(rig, IdOf(rig, "1172"));
        await rig.Model.SetRegister(false, IdOf(rig, "1171"));
        await rig.Advance(0);
        Assert.Equal([B], rig.View().Accounts.Select(a => a.Id).ToArray());
    }

    [Fact(DisplayName = "does not switch off a profile whose account has a call, and says so in a toast")]
    public async Task DoesNotSwitchOffWithCall()
    {
        var rig = await Two();
        var id = IdOf(rig, "1171");
        await SwitchOn(rig, id);
        rig.Model.Actions.SetTarget("1003");
        rig.Model.Actions.Call(false);
        await rig.Advance(0);
        await rig.Model.SetRegister(false, id);
        await rig.Advance(0);
        Assert.True(rig.Store.IsSwitchedOn(id));
        Assert.Equal([A], rig.View().Accounts.Select(a => a.Id).ToArray());
        Assert.Equal(Dump.Of(Toast("accountEditorRegisterBusy", "phone.fill")), Dump.Of(rig.View().Toast));
    }

    [Fact(DisplayName = "refuses to switch on a profile that duplicates an earlier one, with a toast")]
    public async Task RefusesDuplicateSwitchOn()
    {
        var storage = new MemoryStorage();
        static string Stored(string id, string label) =>
            $"{{\"id\":\"{id}\",\"label\":\"{label}\",\"user\":\"1171\",\"domain\":\"127.0.0.1\",\"port\":5070,\"transport\":\"udp\",\"register\":false}}";
        await storage.SetItem("accountProfiles", "[" + Stored("AAAAAAAA-0000-4000-8000-000000000001", "First") + "," + Stored("AAAAAAAA-0000-4000-8000-000000000002", "Second") + "]");
        await storage.SetItem("didMigrateLegacyAccount", "true");
        await storage.SetItem("didMigrateRegisterSwitch", "true");
        var rig = await EditorRig.MakeEditorRig(new EditorRigOptions { Storage = storage });
        await rig.Model.SetRegister(true, "AAAAAAAA-0000-4000-8000-000000000002");
        Assert.False(rig.Store.IsSwitchedOn("AAAAAAAA-0000-4000-8000-000000000002"));
        Assert.Equal(Dump.Of(Toast("accountDuplicateRefused", "exclamationmark.triangle.fill")), Dump.Of(rig.View().Toast));
    }

    [Fact(DisplayName = "ignores an unknown profile id")]
    public async Task IgnoresUnknownId()
    {
        var rig = await Two();
        await rig.Model.SetRegister(true, "NOPE");
        Assert.Empty(rig.View().Accounts);
        Assert.Equal(new RegistrationState.Idle(), rig.Model.Registration("NOPE"));
    }

    [Fact(DisplayName = "is refused for every profile in a session launched with account flags")]
    public async Task RefusedInCliSession()
    {
        var rig = await EditorRig.MakeEditorRig(new EditorRigOptions { LaunchArgs = LaunchFlags });
        var store = rig.Model.AccountStore;
        var id = store.Profiles[0].Id;
        Assert.False(rig.Model.CanModifyProfile(id));
        var before = store.IsSwitchedOn(id);
        await rig.Model.SetRegister(!before, id);
        Assert.Equal(before, store.IsSwitchedOn(id));
    }

    // describe: saving a profile
    [Fact(DisplayName = "saves a new profile switched off, with its password in the secret store and nothing registered")]
    public async Task SavesNewProfile()
    {
        var rig = await Two();
        var result = await rig.Model.SaveProfile(AccountProfiles.MakeDraft(
            label: "Spare", user: " 1173 ", password: "s3cret", domain: "127.0.0.1", portText: "5070", transport: Transport.Tcp, outboundProxyText: "proxy:5080"));
        var ok = Assert.IsType<SaveResult.Ok>(result);
        Assert.Equal(("Spare", "1173", "127.0.0.1", 5070, Transport.Tcp, "proxy:5080", false),
            (ok.Profile.Label, ok.Profile.User, ok.Profile.Domain, ok.Profile.Port, ok.Profile.Transport, ok.Profile.OutboundProxy, ok.Profile.Register));
        var saved = rig.Store.Profiles[^1];
        Assert.Equal("1173", saved.User);
        Assert.Equal("s3cret", await rig.Secrets.Load(saved.Id));
        Assert.Empty(rig.View().Accounts);
    }

    [Fact(DisplayName = "reports every invalid field, in the order user, domain, port, and saves nothing")]
    public async Task ReportsEveryInvalidField()
    {
        var rig = await Two();
        var result = await rig.Model.SaveProfile(AccountProfiles.MakeDraft(user: " ", domain: "", portText: "70000"));
        var failure = Assert.IsType<SaveResult.Failure>(result);
        var invalid = Assert.IsType<AccountSaveError.Invalid>(failure.Error);
        Assert.Equal([AccountValidationError.EmptyUser, AccountValidationError.EmptyDomain, AccountValidationError.InvalidPort], invalid.Errors.ToArray());
        Assert.Equal(2, rig.Store.Profiles.Count);
    }

    [Fact(DisplayName = "refuses a second profile of the same user and server with a toast")]
    public async Task RefusesSecondProfile()
    {
        var rig = await Two();
        var result = await rig.Model.SaveProfile(AccountProfiles.MakeDraft(user: "1171", domain: "127.0.0.1"));
        var refused = Assert.IsType<AccountSaveError.Refused>(Assert.IsType<SaveResult.Failure>(result).Error);
        Assert.Equal(AccountRefusal.DuplicateAccount, refused.Reason);
        Assert.Equal(Dump.Of(Toast("accountDuplicateRefused", "exclamationmark.triangle.fill")), Dump.Of(rig.View().Toast));
        Assert.Equal(2, rig.Store.Profiles.Count);
    }

    [Fact(DisplayName = "keeps the saved password when the draft has none")]
    public async Task KeepsSavedPassword()
    {
        var rig = await Two();
        var id = IdOf(rig, "1171");
        await rig.Model.SaveProfile(AccountProfiles.MakeDraft(id: id, label: "Alice", user: "1171", domain: "127.0.0.1", portText: "5070"));
        Assert.Equal("pw", await rig.Secrets.Load(id));
        Assert.Equal("Alice", rig.Store.Profiles[0].Label);
    }

    [Fact(DisplayName = "registers a switched-on profile again with what was saved")]
    public async Task RegistersAgainWithSaved()
    {
        var rig = await Two();
        var id = IdOf(rig, "1171");
        await SwitchOn(rig, id);
        var result = await rig.Model.SaveProfile(AccountProfiles.MakeDraft(
            id: id, label: "Alice", user: "1171", domain: "127.0.0.1", portText: "5071", transport: Transport.Tcp, register: true));
        Assert.IsType<SaveResult.Ok>(result);
        await rig.Advance(0);
        await rig.Advance(300);
        Assert.Equal(
            ["unregistering 1171@127.0.0.1", "registering 1171@127.0.0.1:5071 over TCP", "1171: registered, expires in 3599 s"],
            Lines(rig).TakeLast(3).ToArray());
        Assert.Equal(Dump.Of(new object[][] { ["Alice", 5071] }), Dump.Of(rig.View().Accounts.Select(a => new object[] { a.Label, a.Port })));
    }

    [Fact(DisplayName = "does not touch a profile whose account has a call")]
    public async Task DoesNotTouchProfileWithCall()
    {
        var rig = await Two();
        var id = IdOf(rig, "1171");
        await SwitchOn(rig, id);
        rig.Model.Actions.SetTarget("1003");
        rig.Model.Actions.Call(false);
        await rig.Advance(0);
        var result = await rig.Model.SaveProfile(AccountProfiles.MakeDraft(id: id, label: "Changed", user: "1171", domain: "127.0.0.1", register: true));
        var refused = Assert.IsType<AccountSaveError.Refused>(Assert.IsType<SaveResult.Failure>(result).Error);
        Assert.Equal(AccountRefusal.CallInProgress, refused.Reason);
        Assert.Equal("Alice (1171)", rig.Store.Profiles[0].Label);
    }

    [Fact(DisplayName = "refuses every save in a session launched with account flags")]
    public async Task RefusesSaveInCliSession()
    {
        var rig = await EditorRig.MakeEditorRig(new EditorRigOptions { LaunchArgs = LaunchFlags });
        var result = await rig.Model.SaveProfile(AccountProfiles.MakeDraft(user: "9", domain: "x"));
        var refused = Assert.IsType<AccountSaveError.Refused>(Assert.IsType<SaveResult.Failure>(result).Error);
        Assert.Equal(AccountRefusal.EphemeralCLISession, refused.Reason);
    }

    [Fact(DisplayName = "tells a storage failure: a storage error, a warning line")]
    public async Task TellsStorageFailure()
    {
        var storage = new BreakableStorage();
        var rig = await EditorRig.MakeEditorRig(new EditorRigOptions { Storage = storage });
        storage.Broken = true;
        var result = await rig.Model.SaveProfile(AccountProfiles.MakeDraft(user: "1", domain: "d"));
        Assert.IsType<AccountSaveError.Storage>(Assert.IsType<SaveResult.Failure>(result).Error);
        var last = rig.View().Log[^1];
        Assert.Equal((LogKind.Warning, "account save failed: disk full"), (last.Kind, last.Text));
    }

    // describe: deleting a profile
    [Fact(DisplayName = "removes the profile and its saved password")]
    public async Task RemovesProfileAndPassword()
    {
        var rig = await Two();
        var id = IdOf(rig, "1172");
        await rig.Model.DeleteProfile(id);
        Assert.Equal(["1171"], rig.Store.Profiles.Select(p => p.User).ToArray());
        Assert.Null(await rig.Secrets.Load(id));
    }

    [Fact(DisplayName = "unregisters a switched-on profile first")]
    public async Task UnregistersFirst()
    {
        var rig = await Two();
        var id = IdOf(rig, "1171");
        await SwitchOn(rig, id);
        await rig.Model.DeleteProfile(id);
        await rig.Advance(0);
        Assert.Empty(rig.View().Accounts);
        Assert.Equal("unregistering 1171@127.0.0.1", Lines(rig).Last());
    }

    [Fact(DisplayName = "keeps a profile whose account has a call")]
    public async Task KeepsProfileWithCall()
    {
        var rig = await Two();
        var id = IdOf(rig, "1171");
        await SwitchOn(rig, id);
        rig.Model.Actions.SetTarget("1003");
        rig.Model.Actions.Call(false);
        await rig.Advance(0);
        await rig.Model.DeleteProfile(id);
        Assert.Equal(2, rig.Store.Profiles.Count);
    }

    [Fact(DisplayName = "forgets the dialer account when its profile goes")]
    public async Task ForgetsDialerAccount()
    {
        var rig = await Two();
        await rig.Model.SetRegister(true, IdOf(rig, "1171"));
        await SwitchOn(rig, IdOf(rig, "1172"));
        rig.Model.Actions.SetDialFrom(B);
        await rig.Model.DeleteProfile(IdOf(rig, "1172"));
        await rig.Advance(0);
        Assert.Null(rig.Model.DialFromKey);
    }

    // describe: the saved password
    [Fact(DisplayName = "is read by profile id, empty when none was saved")]
    public async Task ReadByProfileId()
    {
        var rig = await Two();
        Assert.Equal("pw", await rig.Model.LoadPassword(IdOf(rig, "1171")));
        Assert.Equal("", await rig.Model.LoadPassword("NOPE"));
    }

    [Fact(DisplayName = "fills the sign-in form from a profile, its password following the read")]
    public async Task FillsFormFromProfile()
    {
        // NOT-1:1 in form (accountEditor.test.ts:239): the TS asserts the form while the password read is pending (a microtask in TS).
        // C# runs the read inline, so the rig's secret store holds the read pending by hand until the "after" assertions.
        var gate = new GatedSecretStore(new InMemorySecretStore());
        var rig = await EditorRig.MakeEditorRig(new EditorRigOptions
        {
            Secrets = gate,
            Profiles =
            [
                d => d with { User = "1171", Password = "a" },
                d => d with { User = "1172", Password = "b", PortText = "5071", Transport = Transport.Tcp, OutboundProxyText = "p:1" },
            ],
        });
        gate.Hold();
        rig.Model.FillForm(IdOf(rig, "1172"));
        var m = rig.Model;
        Assert.Equal(("1172", "127.0.0.1", "5071", true, "p:1", ""), (m.User, m.Server, m.PortText, m.Tcp, m.OutboundProxy, m.Password));
        Assert.False(m.CanRegister);
        await gate.Release();
        await rig.Advance(0);
        Assert.Equal("b", m.Password);
        Assert.True(m.CanRegister);
    }

    [Fact(DisplayName = "is not put into the form when the form moved to another profile meanwhile")]
    public async Task NotPutIntoMovedForm()
    {
        var rig = await EditorRig.MakeEditorRig(new EditorRigOptions
        {
            Profiles = [d => d with { User = "1171", Password = "a" }, d => d with { User = "1172", Password = "b" }],
        });
        rig.Model.FillForm(IdOf(rig, "1171"));
        rig.Model.FillForm(IdOf(rig, "1172"));
        await rig.Advance(0);
        Assert.Equal("b", rig.Model.Password);
    }

    [Fact(DisplayName = "leaves the form alone for a session launched with account flags")]
    public async Task LeavesFormAloneInCliSession()
    {
        var rig = await EditorRig.MakeEditorRig(new EditorRigOptions { LaunchArgs = ["--user", "1001", "--password", "pw", "--server", "x.example"] });
        rig.Model.FillForm(rig.Model.AccountStore.Profiles[0].Id);
        Assert.Equal("x.example", rig.Model.Server);
    }

    // describe: registering the sign-in form
    [Fact(DisplayName = "saves the form as a profile switched on and registers it")]
    public async Task SavesFormAndRegisters()
    {
        var rig = await EditorRig.MakeEditorRig(new EditorRigOptions { Synthetic = false });
        rig.Model.User = " 2001 ";
        rig.Model.Password = "pw2";
        rig.Model.Server = "127.0.0.1";
        rig.Model.PortText = "5070";
        rig.Model.Tcp = true;
        rig.Model.OutboundProxy = "";
        await rig.Model.Register();
        await rig.Advance(0);
        await rig.Advance(300);
        var saved = rig.Store.Profiles[0];
        Assert.Equal(("2001", true, Transport.Tcp), (saved.User, saved.Register, saved.Transport));
        Assert.Equal("pw2", await rig.Secrets.Load(saved.Id));
        Assert.Equal(
            Dump.Of(new object[][] { ["2001@127.0.0.1", "registered"] }),
            Dump.Of(rig.View().Accounts.Select(a => new object[] { a.Id, a.Registration is RegistrationState.Registered ? "registered" : "other" })));
    }

    [Fact(DisplayName = "registers without saving a profile when launched with --synthetic: saved profiles keep what they were")]
    public async Task RegistersWithoutSavingWhenSynthetic()
    {
        var rig = await EditorRig.MakeEditorRig();
        rig.Model.User = "2001";
        rig.Model.Password = "x";
        rig.Model.Server = "127.0.0.1";
        rig.Model.PortText = "5070";
        await rig.Model.Register();
        await rig.Advance(0);
        Assert.Empty(rig.Store.Profiles);
        Assert.Equal(["2001@127.0.0.1"], rig.View().Accounts.Select(a => a.Id).ToArray());
    }

    [Fact(DisplayName = "does nothing while the form is incomplete")]
    public async Task DoesNothingWhileIncomplete()
    {
        var rig = await EditorRig.MakeEditorRig();
        await rig.Model.Register();
        Assert.Empty(rig.Store.Profiles);
    }

    [Fact(DisplayName = "reuses the profile of the same user and server and keeps its label")]
    public async Task ReusesProfile()
    {
        var rig = await EditorRig.MakeEditorRig(new EditorRigOptions
        {
            Synthetic = false,
            Profiles = [d => d with { Label = "Alice (1171)", User = "1171" }, d => d with { Label = "Bob (1172)", User = "1172" }],
        });
        rig.Model.User = "1171";
        rig.Model.Password = "new";
        rig.Model.Server = "127.0.0.1";
        rig.Model.PortText = "5070";
        await rig.Model.Register();
        await rig.Advance(0);
        Assert.Equal(
            Dump.Of(new object[][] { ["Alice (1171)", true], ["Bob (1172)", false] }),
            Dump.Of(rig.Store.Profiles.Select(p => new object[] { p.Label, p.Register })));
    }

    // describe: what the account editor shows
    [Fact(DisplayName = "is absent until the sheet is opened, and gone once it is closed")]
    public async Task AbsentUntilOpened()
    {
        var rig = await Two();
        Assert.Null(rig.View().AccountEditor);
        rig.Model.Actions.OpenAccountEditor();
        Assert.NotNull(rig.View().AccountEditor);
        rig.Model.Actions.CloseAccountEditor();
        Assert.Null(rig.View().AccountEditor);
    }

    [Fact(DisplayName = "lists each profile with its subtitle, switch, registration and whether it can be changed")]
    public async Task ListsEachProfile()
    {
        var rig = await Two();
        await SwitchOn(rig, IdOf(rig, "1171"));
        rig.Model.Actions.OpenAccountEditor();
        var expected = new AccountEditorView(false,
        [
            new EditorProfileView(IdOf(rig, "1171"), "Alice (1171)", "1171@127.0.0.1:5070 · UDP", true, new RegistrationState.Registered(3599), false, true, rig.Store.Profiles[0]),
            new EditorProfileView(IdOf(rig, "1172"), "Bob (1172)", "1172@127.0.0.1:5070 · UDP", false, new RegistrationState.Idle(), false, true, rig.Store.Profiles[1]),
        ]);
        Assert.Equal(Dump.Of(expected), Dump.Of(rig.View().AccountEditor));
    }

    [Fact(DisplayName = "marks the profile of an account in a call busy and fixed")]
    public async Task MarksBusyProfile()
    {
        var rig = await Two();
        await SwitchOn(rig, IdOf(rig, "1171"));
        rig.Model.Actions.SetTarget("1003");
        rig.Model.Actions.Call(false);
        await rig.Advance(0);
        rig.Model.Actions.OpenAccountEditor();
        var first = rig.View().AccountEditor!.Profiles[0];
        Assert.Equal((true, false), (first.Busy, first.CanModify));
    }

    [Fact(DisplayName = "says a session launched with account flags is fixed")]
    public async Task SaysCliSessionIsFixed()
    {
        var rig = await EditorRig.MakeEditorRig(new EditorRigOptions { LaunchArgs = LaunchFlags });
        rig.Model.Actions.OpenAccountEditor();
        Assert.True(rig.View().AccountEditor!.Ephemeral);
        Assert.True(rig.View().AccountEditor!.Profiles.All(p => !p.CanModify));
    }

    [Fact(DisplayName = "hands the save, switch, delete and password read of the model to the buttons")]
    public async Task HandsOffToModel()
    {
        var rig = await Two();
        var id = IdOf(rig, "1172");
        Assert.Equal("pw", await rig.Model.Actions.LoadPassword(id));
        rig.Model.Actions.SetRegister(id, true);
        await rig.Advance(0);
        Assert.True(rig.Store.IsSwitchedOn(id));
        Assert.IsType<SaveResult.Failure>(await rig.Model.Actions.SaveProfile(AccountProfiles.MakeDraft(user: "", domain: "")));
        await rig.Model.Actions.DeleteProfile(id);
        Assert.Equal(["1171"], rig.Store.Profiles.Select(p => p.User).ToArray());
    }
}
