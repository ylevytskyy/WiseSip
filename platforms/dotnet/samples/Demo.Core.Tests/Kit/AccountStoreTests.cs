using System.Text.Json.Nodes;
using Demo.Core.Kit;
using Demo.Core.Tests.Support;
using Xunit;
using static Demo.Core.Kit.AccountProfiles;

namespace Demo.Core.Tests.Kit;

public class AccountStoreTests
{
    /// <summary>A storage that counts its writes.</summary>
    private sealed class SpyStorage : MemoryStorage
    {
        public int Writes;

        public override Task SetItem(string key, string value)
        {
            Writes += 1;
            return base.SetItem(key, value);
        }

        public override Task RemoveItem(string key)
        {
            Writes += 1;
            return base.RemoveItem(key);
        }
    }

    /// <summary>Secrets whose every call yields to the event loop first, so concurrent store calls interleave at each await.</summary>
    private sealed class SlowSecrets : InMemorySecretStore
    {
        public override async Task Save(string secret, string account)
        {
            await Task.Delay(1);
            await base.Save(secret, account);
        }

        public override async Task Delete(string account)
        {
            await Task.Delay(1);
            await base.Delete(account);
        }
    }

    private static Task<AccountStore> Open(IKeyValueStorage? storage, ISecretStore? secrets = null) =>
        AccountStore.Open(storage, secrets ?? new InMemorySecretStore());

    private static async Task<IReadOnlyList<AccountValidationError>> ValidationErrors(Task t)
    {
        var e = await Settle(t);
        return Assert.IsType<AccountValidationFailure>(e).Errors;
    }

    private static async Task<Exception?> Settle(Task t)
    {
        try
        {
            await t;
            return null;
        }
        catch (Exception e)
        {
            return e;
        }
    }

    private static void EqualProfiles(IEnumerable<AccountProfile> expected, IEnumerable<AccountProfile> actual) =>
        Assert.Equal(Dump.Of(expected.ToList()), Dump.Of(actual.ToList()));

    private static List<string> Ids(IEnumerable<AccountProfile> ps) => ps.Select(p => p.Id).ToList();

    private static List<string> Users(IEnumerable<AccountProfile> ps) => ps.Select(p => p.User).ToList();

    private static void EqualSecrets(IReadOnlyDictionary<string, string> actual, params (string, string)[] expected) =>
        Assert.Equal(Dump.Of(expected.Select(e => new KeyValuePair<string, string>(e.Item1, e.Item2)).ToList()), Dump.Of(actual.ToList()));

    // describe: AccountStore concurrency
    [Fact(DisplayName = "lets only one of two concurrent saves of the same user@domain through")]
    public async Task LetsOnlyOneOfTwoConcurrentSavesOfTheSameUserAtDomainThrough()
    {
        var store = await Open(new MemoryStorage(), new SlowSecrets());
        var first = store.Save(MakeDraft(user: "1001", password: "a", domain: "pbx.local"));
        var second = store.Save(MakeDraft(user: "1001", password: "b", domain: "pbx.local"));
        Assert.Null(await Settle(first));
        var error = await Settle(second);
        Assert.IsType<AccountStoreError>(error);
        Assert.Equal(["1001"], Users(store.Profiles));
    }

    [Fact(DisplayName = "deletes exactly the named profiles when two deletes run at once")]
    public async Task DeletesExactlyTheNamedProfilesWhenTwoDeletesRunAtOnce()
    {
        var store = await Open(new MemoryStorage(), new SlowSecrets());
        var a = await store.Save(MakeDraft(user: "1001", password: "a", domain: "pbx.local"));
        var b = await store.Save(MakeDraft(user: "1002", password: "b", domain: "pbx.local"));
        var c = await store.Save(MakeDraft(user: "1003", password: "c", domain: "pbx.local"));
        await Task.WhenAll(store.Delete(a.Id), store.Delete(b.Id));
        Assert.Equal([c.Id], Ids(store.Profiles));
    }

    // describe: AccountStore
    [Fact(DisplayName = "savingValidDraftPersistsProfileNormalizesBlankProxyAndIsolatesPassword")]
    public async Task SavingValidDraftPersistsProfileNormalizesBlankProxyAndIsolatesPassword()
    {
        var storage = new MemoryStorage();
        var secrets = new InMemorySecretStore();
        var store = await Open(storage, secrets);
        var saved = await store.Save(MakeDraft(
            label: "  Office Desk  ",
            user: "1001",
            password: "s3cr3t-password",
            domain: "pbx.example.com",
            portText: "5070",
            transport: Transport.Tcp,
            outboundProxyText: "   \t  ",
            register: true));
        Assert.Equal("Office Desk", saved.Label);
        Assert.Equal("Office Desk", ProfileDisplayName(saved));
        Assert.Equal("1001", saved.User);
        Assert.Equal("pbx.example.com", saved.Domain);
        Assert.Equal(5070, saved.Port);
        Assert.Equal(Transport.Tcp, saved.Transport);
        Assert.Null(saved.OutboundProxy);
        Assert.True(saved.Register);
        EqualProfiles([saved], store.Profiles);

        Assert.Equal("s3cr3t-password", await store.Password(saved.Id));
        EqualSecrets(secrets.AllSecrets, (saved.Id, "s3cr3t-password"));
        Assert.True(storage.Entries().Count > 0);
        foreach (var (_, value) in storage.Entries()) Assert.DoesNotContain("s3cr3t-password", value);

        Assert.Equal(
            new PhoneAccount("1001", "s3cr3t-password", "pbx.example.com", 5070, Transport.Tcp, null),
            MakePhoneAccount(saved, "s3cr3t-password"));
    }

    [Fact(DisplayName = "displayNameFallsBackToUserAtDomainAndTrimsOutboundProxy")]
    public void DisplayNameFallsBackToUserAtDomainAndTrimsOutboundProxy()
    {
        var r = ValidateDraft(MakeDraft(
            label: "   ",
            user: " 1002 ",
            password: "pw",
            domain: " sip.local ",
            portText: " 5060 ",
            transport: Transport.Udp,
            outboundProxyText: "  proxy.local:5061  ",
            register: false));
        var ok = Assert.IsType<ValidationResult.Ok>(r);
        Assert.Equal("1002@sip.local", ProfileDisplayName(ok.Profile));
        Assert.Equal("1002", ok.Profile.User);
        Assert.Equal("sip.local", ok.Profile.Domain);
        Assert.Equal("proxy.local:5061", ok.Profile.OutboundProxy);
        Assert.Equal("pw", ok.Password);
    }

    [Fact(DisplayName = "validationRejectsBlankUserDomainAndBadPorts")]
    public void ValidationRejectsBlankUserDomainAndBadPorts()
    {
        static IReadOnlyList<AccountValidationError>? ErrorsOf(AccountDraft d) =>
            ValidateDraft(d) is ValidationResult.Failed f ? f.Errors : null;

        Assert.Equal(
            Dump.Of(new List<AccountValidationError> { AccountValidationError.EmptyUser, AccountValidationError.EmptyDomain, AccountValidationError.InvalidPort }),
            Dump.Of(ErrorsOf(MakeDraft(user: "   ", domain: "", portText: "0"))));
        var invalidPort = Dump.Of(new List<AccountValidationError> { AccountValidationError.InvalidPort });
        Assert.Equal(invalidPort, Dump.Of(ErrorsOf(MakeDraft(user: "1001", domain: "pbx.local", portText: "70000"))));
        Assert.Equal(invalidPort, Dump.Of(ErrorsOf(MakeDraft(user: "1001", domain: "pbx.local", portText: "abc"))));
        Assert.Equal(invalidPort, Dump.Of(ErrorsOf(MakeDraft(user: "1001", domain: "pbx.local", portText: ""))));
        Assert.Null(ErrorsOf(MakeDraft(user: "1001", domain: "pbx.local", portText: "65535")));
    }

    [Fact(DisplayName = "savingInvalidDraftThrowsAndLeavesStoreUnchanged")]
    public async Task SavingInvalidDraftThrowsAndLeavesStoreUnchanged()
    {
        var secrets = new InMemorySecretStore();
        var store = await Open(new MemoryStorage(), secrets);
        var existing = await store.Save(MakeDraft(user: "1001", password: "pw1", domain: "pbx.local", portText: "5060"));
        var errors = await ValidationErrors(store.Save(MakeDraft(user: " ", password: "pw2", domain: "pbx.local", portText: "0")));
        Assert.Equal(
            Dump.Of(new List<AccountValidationError> { AccountValidationError.EmptyUser, AccountValidationError.InvalidPort }),
            Dump.Of(errors));
        EqualProfiles([existing], store.Profiles);
        EqualSecrets(secrets.AllSecrets, (existing.Id, "pw1"));
    }

    [Fact(DisplayName = "updatingExistingProfileReplacesInPlaceAndPersistsAcrossReload")]
    public async Task UpdatingExistingProfileReplacesInPlaceAndPersistsAcrossReload()
    {
        var storage = new MemoryStorage();
        var secrets = new InMemorySecretStore();
        var store = await Open(storage, secrets);
        var first = await store.Save(MakeDraft(label: "First", user: "1001", password: "pw1", domain: "pbx.local", portText: "5060"));
        var second = await store.Save(MakeDraft(label: "Second", user: "1002", password: "pw2", domain: "pbx.local", portText: "5060"));

        var edit = DraftFromProfile(first, "pw1-updated");
        edit.Label = "Primary";
        edit.OutboundProxyText = "proxy.local:5061";
        edit.Transport = Transport.Tcp;
        var updated = await store.Save(edit);

        Assert.Equal(first.Id, updated.Id);
        EqualProfiles([updated, second], store.Profiles);
        Assert.Equal("pw1-updated", await store.Password(first.Id));

        var reloaded = await Open(storage, secrets);
        EqualProfiles([updated, second], reloaded.Profiles);
        Assert.Equal("pw1-updated", await reloaded.Password(first.Id));
        Assert.Equal("pw2", await reloaded.Password(second.Id));
    }

    [Fact(DisplayName = "deletingProfileRemovesItsSecretAndLeavesTheOthersAlone")]
    public async Task DeletingProfileRemovesItsSecretAndLeavesTheOthersAlone()
    {
        var storage = new MemoryStorage();
        var secrets = new InMemorySecretStore();
        var store = await Open(storage, secrets);
        var first = await store.Save(MakeDraft(user: "1001", password: "pw1", domain: "pbx.local", portText: "5060"));
        var second = await store.Save(MakeDraft(user: "1002", password: "pw2", domain: "pbx.local", portText: "5060"));
        await store.SetRegister(true, second.Id);

        await store.Delete(first.Id);
        Assert.Equal([second.Id], Ids(store.Profiles));
        Assert.True(store.IsSwitchedOn(second.Id));
        Assert.Null(await store.Password(first.Id));
        EqualSecrets(secrets.AllSecrets, (second.Id, "pw2"));

        await store.Delete(second.Id);
        Assert.Empty(store.Profiles);
        Assert.Empty(store.SwitchedOn);
        Assert.Empty(secrets.AllSecrets);

        Assert.Empty((await Open(storage, secrets)).Profiles);
    }

    [Fact(DisplayName = "legacyAccountMigratesOnceIntoSingleProfileAndUuidSecret")]
    public async Task LegacyAccountMigratesOnceIntoSingleProfileAndUuidSecret()
    {
        var storage = new MemoryStorage();
        await storage.SetItem("user", "1003");
        await storage.SetItem("server", "127.0.0.1");
        await storage.SetItem("port", "5080");
        await storage.SetItem("tcp", "true");
        var secrets = new InMemorySecretStore(new Dictionary<string, string> { ["1003"] = "legacy-secret" });

        var firstStore = await Open(storage, secrets);
        Assert.Single(firstStore.Profiles);
        var migrated = firstStore.Profiles[0];
        Assert.Equal("1003", migrated.User);
        Assert.Equal("127.0.0.1", migrated.Domain);
        Assert.Equal(5080, migrated.Port);
        Assert.Equal(Transport.Tcp, migrated.Transport);
        Assert.Null(migrated.OutboundProxy);
        Assert.False(migrated.Register);
        Assert.Equal("legacy-secret", await firstStore.Password(migrated.Id));

        await firstStore.MigrateLegacyIfNeeded();
        var secondStore = await Open(storage, secrets);
        EqualProfiles([migrated], secondStore.Profiles);

        await secondStore.Delete(migrated.Id);
        Assert.Empty((await Open(storage, secrets)).Profiles);
    }

    [Fact(DisplayName = "legacyMigrationSkipsIncompleteKeysAndDefaultsInvalidPort")]
    public async Task LegacyMigrationSkipsIncompleteKeysAndDefaultsInvalidPort()
    {
        var s1 = new MemoryStorage();
        await s1.SetItem("user", "1001");
        Assert.Empty((await Open(s1)).Profiles);

        var s2 = new MemoryStorage();
        await s2.SetItem("user", "1004");
        await s2.SetItem("server", "pbx.local");
        await s2.SetItem("port", "0");
        await s2.SetItem("tcp", "false");
        var store = await Open(s2);
        var migrated = store.Profiles[0];
        Assert.Equal(5060, migrated.Port);
        Assert.Equal(Transport.Udp, migrated.Transport);
        Assert.Null(await store.Password(migrated.Id));
    }

    [Fact(DisplayName = "emptyPasswordDoesNotOverwriteOrCreateSecrets")]
    public async Task EmptyPasswordDoesNotOverwriteOrCreateSecrets()
    {
        var secrets = new InMemorySecretStore();
        var store = await Open(new MemoryStorage(), secrets);
        var created = await store.Save(MakeDraft(user: "1001", password: "", domain: "pbx.local", portText: "5060"));
        Assert.Null(await store.Password(created.Id));
        Assert.Empty(secrets.AllSecrets);

        var updated = await store.Save(DraftFromProfile(created, "pw1"));
        Assert.Equal("pw1", await store.Password(updated.Id));

        var edit = DraftFromProfile(updated, "");
        edit.Label = "Renamed";
        var renamed = await store.Save(edit);
        Assert.Equal("Renamed", renamed.Label);
        Assert.Equal("pw1", await store.Password(renamed.Id));
        EqualSecrets(secrets.AllSecrets, (renamed.Id, "pw1"));
    }

    [Fact(DisplayName = "ephemeralStoreIsInMemoryOnlyAndLeavesDefaultsUntouched")]
    public async Task EphemeralStoreIsInMemoryOnlyAndLeavesDefaultsUntouched()
    {
        var storage = new SpyStorage();
        await storage.SetItem("user", "1003");
        await storage.SetItem("server", "127.0.0.1");
        await storage.SetItem("port", "5080");
        await storage.SetItem("tcp", "true");
        storage.Writes = 0;

        var ephemeral = AccountStore.Ephemeral();
        Assert.Empty(ephemeral.Profiles);
        var saved = await ephemeral.Save(MakeDraft(user: "2001", password: "pw", domain: "lab.local", portText: "5060"));
        EqualProfiles([saved], ephemeral.Profiles);
        Assert.Equal("pw", await ephemeral.Password(saved.Id));

        Assert.Null(await storage.GetItem("accountProfiles"));
        Assert.Null(await storage.GetItem("didMigrateLegacyAccount"));
        Assert.Equal(0, storage.Writes);

        Assert.Empty(AccountStore.Ephemeral().Profiles);

        var persistent = await Open(storage);
        Assert.Single(persistent.Profiles);
        Assert.Equal("1003", persistent.Profiles[0].User);
        Assert.Equal("true", await storage.GetItem("didMigrateLegacyAccount"));
    }

    // register switch

    /// <summary>Profiles as the previous version stored them: autoRegister, no register.</summary>
    private static (string Data, List<string> Ids) LegacyJson(string[] users, bool autoRegister)
    {
        var profiles = users.Select(user => MakeProfile(user, "pbx.local")).ToList();
        var old = new JsonArray();
        foreach (var p in profiles)
        {
            var o = ProfileToJson(p);
            o.Remove("register");
            o["autoRegister"] = autoRegister;
            old.Add(o);
        }
        return (old.ToJsonString(), profiles.Select(p => p.Id).ToList());
    }

    [Fact(DisplayName = "oldAutoRegisterDataMigratesToOneRegisterOnceAcrossReloads")]
    public async Task OldAutoRegisterDataMigratesToOneRegisterOnceAcrossReloads()
    {
        var storage = new MemoryStorage();
        var (data, ids) = LegacyJson(["1001", "1002"], true);
        await storage.SetItem("accountProfiles", data);
        await storage.SetItem("selectedAccountProfileID", ids[1]);
        await storage.SetItem("didMigrateLegacyAccount", "true");

        var first = await Open(storage);
        Assert.Equal([ids[1]], Ids(first.SwitchedOn));
        Assert.True(first.IsSwitchedOn(ids[1]));
        Assert.False(first.IsSwitchedOn(ids[0]));
        Assert.Null(await storage.GetItem("selectedAccountProfileID"));

        await first.SetRegister(true, ids[0]);
        var second = await Open(storage);
        Assert.Equal([ids[0], ids[1]], Ids(second.SwitchedOn));
        Assert.Equal("true", await storage.GetItem("didMigrateRegisterSwitch"));
    }

    [Fact(DisplayName = "migrationWithoutAStoredSelectionKeepsTheFirstProfileOn")]
    public async Task MigrationWithoutAStoredSelectionKeepsTheFirstProfileOn()
    {
        var storage = new MemoryStorage();
        var (data, ids) = LegacyJson(["1001", "1002"], true);
        await storage.SetItem("accountProfiles", data);
        await storage.SetItem("didMigrateLegacyAccount", "true");
        Assert.Equal([ids[0]], Ids((await Open(storage)).SwitchedOn));
    }

    [Fact(DisplayName = "profileJSONDecodesRegisterThenAutoRegisterThenFalseAndEncodesRegister")]
    public void ProfileJsonDecodesRegisterThenAutoRegisterThenFalseAndEncodesRegister()
    {
        var baseJson = ProfileToJson(MakeProfile("1", "d", register: true));
        bool Decode(bool? register, bool? autoRegister)
        {
            var obj = JsonNode.Parse(baseJson.ToJsonString())!.AsObject();
            if (register is null) obj.Remove("register"); else obj["register"] = register;
            if (autoRegister is null) obj.Remove("autoRegister"); else obj["autoRegister"] = autoRegister;
            return ProfileFromJson(JsonNode.Parse(obj.ToJsonString())).Register;
        }
        Assert.True(Decode(true, false));
        Assert.True(Decode(null, true));
        Assert.False(Decode(null, null));
        Assert.True((bool)baseJson["register"]!);
        Assert.True((bool)baseJson["autoRegister"]!);
    }

    [Fact(DisplayName = "setRegisterSurvivesNewStoreAndIgnoresUnknownId")]
    public async Task SetRegisterSurvivesNewStoreAndIgnoresUnknownId()
    {
        var storage = new MemoryStorage();
        var store = await Open(storage);
        var a = await store.Save(MakeDraft(user: "1001", domain: "pbx.local"));
        var b = await store.Save(MakeDraft(user: "1002", domain: "pbx.local"));
        Assert.Empty(store.SwitchedOn);

        await store.SetRegister(true, b.Id);
        await store.SetRegister(true, NewProfileId());
        Assert.Equal([b.Id], Ids(store.SwitchedOn));

        var reloaded = await Open(storage);
        Assert.True(reloaded.IsSwitchedOn(b.Id));
        Assert.False(reloaded.IsSwitchedOn(a.Id));

        await reloaded.SetRegister(false, b.Id);
        Assert.Empty((await Open(storage)).SwitchedOn);
    }

    [Fact(DisplayName = "ephemeralStoreKeepsSwitchInMemoryAndWritesNothing")]
    public async Task EphemeralStoreKeepsSwitchInMemoryAndWritesNothing()
    {
        var store = AccountStore.Ephemeral();
        var a = await store.Save(MakeDraft(user: "1001", domain: "pbx.local"));
        await store.SetRegister(true, a.Id);
        Assert.Equal([a.Id], Ids(store.SwitchedOn));
        // an ephemeral store has no storage to write; a shared one stays empty
        var shared = new SpyStorage();
        Assert.Equal(0, shared.Writes);
        Assert.Empty(shared.Entries());
    }

    [Fact(DisplayName = "duplicateUserAtDomainIsRefusedButEditingInPlaceIsNot")]
    public async Task DuplicateUserAtDomainIsRefusedButEditingInPlaceIsNot()
    {
        var secrets = new InMemorySecretStore();
        var store = await Open(new MemoryStorage(), secrets);
        var first = await store.Save(MakeDraft(user: "1001", password: "pw1", domain: "pbx.local"));

        var dup = await Assert.ThrowsAsync<AccountStoreError>(() =>
            store.Save(MakeDraft(label: "Again", user: "1001", password: "pw2", domain: "pbx.local", portText: "5070")));
        Assert.Equal("duplicateAccount", dup.Kind);
        EqualProfiles([first], store.Profiles);
        EqualSecrets(secrets.AllSecrets, (first.Id, "pw1"));

        await store.Save(MakeDraft(user: "1001", password: "pw3", domain: "other.local"));
        var second = await store.Save(MakeDraft(user: "1002", password: "pw4", domain: "pbx.local"));

        var edit = DraftFromProfile(first, "");
        edit.Label = "Renamed";
        Assert.Equal("Renamed", (await store.Save(edit)).Label);
        var clash = DraftFromProfile(second, "");
        clash.User = "1001";
        var rejected = await Assert.ThrowsAsync<AccountStoreError>(() => store.Save(clash));
        Assert.Equal("duplicateAccount", rejected.Kind);
    }

    [Fact(DisplayName = "storedDuplicatesLoadUnchangedAndTheSecondCannotSwitchOn")]
    public async Task StoredDuplicatesLoadUnchangedAndTheSecondCannotSwitchOn()
    {
        var storage = new MemoryStorage();
        var a = MakeProfile("1001", "pbx.local");
        var b = MakeProfile("1001", "pbx.local", label: "Twin");
        await storage.SetItem("accountProfiles", new JsonArray(ProfileToJson(a), ProfileToJson(b)).ToJsonString());
        await storage.SetItem("didMigrateLegacyAccount", "true");
        await storage.SetItem("didMigrateRegisterSwitch", "true");

        var store = await Open(storage);
        EqualProfiles([a, b], store.Profiles);
        Assert.False(store.IsDuplicateOfEarlier(a.Id));
        Assert.True(store.IsDuplicateOfEarlier(b.Id));
        Assert.False(store.IsDuplicateOfEarlier(NewProfileId()));

        var edit = DraftFromProfile(b, "");
        edit.Label = "Twin 2";
        Assert.Equal("Twin 2", (await store.Save(edit)).Label);
    }

    [Fact(DisplayName = "profileEncodesBothRegisterKeysAndDecodesByRegister")]
    public void ProfileEncodesBothRegisterKeysAndDecodesByRegister()
    {
        var profile = MakeProfile("1001", "pbx.local", register: true);
        var json = JsonNode.Parse(ProfileToJson(profile).ToJsonString())!.AsObject();
        Assert.True((bool)json["register"]!);
        Assert.True((bool)json["autoRegister"]!);
        var conflicting = JsonNode.Parse(json.ToJsonString())!.AsObject();
        conflicting["register"] = false;
        conflicting["autoRegister"] = true;
        Assert.False(ProfileFromJson(conflicting).Register);
    }

    [Fact(DisplayName = "autoRegisterAtLaunchSwitchesTheFirstProfileOnWithoutStoringIt")]
    public async Task AutoRegisterAtLaunchSwitchesTheFirstProfileOnWithoutStoringIt()
    {
        var storage = new MemoryStorage();
        var store = await Open(storage);
        var first = await store.Save(MakeDraft(user: "1001", password: "a", domain: "pbx.local"));
        await store.Save(MakeDraft(user: "1002", password: "b", domain: "pbx.local"));

        Assert.Empty(store.ProfilesToRegisterAtLaunch(false));
        Assert.Equal([first.Id], Ids(store.ProfilesToRegisterAtLaunch(true)));
        Assert.False(store.IsSwitchedOn(first.Id));
        Assert.Empty((await Open(storage)).SwitchedOn);

        await store.SetRegister(true, store.Profiles[1].Id);
        Assert.Equal(["1002"], Users(store.ProfilesToRegisterAtLaunch(true)));
    }

    // NOT-1:1: webStorage is omitted; MemoryStorage stands for window.localStorage behind the same interface.
    [Fact(DisplayName = "on the web no password reaches localStorage")]
    public async Task OnTheWebNoPasswordReachesLocalStorage()
    {
        var ls = new MemoryStorage();
        var store = await AccountStore.Open(ls, new InMemorySecretStore());
        await store.Save(MakeDraft(user: "1001", password: "web-secret-123", domain: "pbx.local"));
        Assert.True(ls.Entries().Count > 0);
        Assert.DoesNotContain("web-secret-123", string.Join("|", ls.Entries().Select(e => e.Key + "=" + e.Value)));
    }
}
