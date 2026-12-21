using Demo.Core.Kit;
using Demo.Launch;
using Demo.Secrets;
using Xunit;

namespace Demo.Tests.Secrets;

/// <summary>The stage the verify script runs: a saved account's password is in the Keychain and absent from the JSON file.</summary>
[Trait("Category", "Secrets")]
public class SecretsStageTests
{
    private const string Password = "stage-Pa55-w0rd-8431";
    private const string User = "stage1001";

    private static async Task<(string Id, string Json)> SaveOne(TempKeychain kc, string jsonPath)
    {
        var store = await AccountStore.Open(new JsonFileStorage(jsonPath), new KeychainSecretStore(kc.Service, keychainPath: kc.Path));
        var profile = await store.Save(AccountProfiles.MakeDraft(label: "Stage", user: User, password: Password, domain: "127.0.0.1", portText: "5070"));
        return (profile.Id, jsonPath);
    }

    private static async Task<(int Exit, string Out)> DirectFind(TempKeychain kc, string id)
    {
        var (exit, output, _) = await new SecurityTool().Run(["find-generic-password", "-a", id, "-s", kc.Service, "-w", kc.Path], null, TimeSpan.FromSeconds(10));
        return (exit, output.TrimEnd('\n'));
    }

    [Fact(DisplayName = "a saved account's password is in the Keychain when read by a direct security call")]
    public async Task PasswordIsInKeychain()
    {
        Assert.SkipUnless(OperatingSystem.IsMacOS(), "the Keychain test runs on macOS only");
        await using var kc = await TempKeychain.Create();
        var json = Path.Combine(Path.GetTempPath(), "stage-" + Guid.NewGuid().ToString("N") + ".json");
        try
        {
            var (id, _) = await SaveOne(kc, json);
            var (exit, got) = await DirectFind(kc, id);
            Assert.Equal(0, exit);
            Assert.True(got == Password, "the direct find returns the saved password");
        }
        finally
        {
            File.Delete(json);
        }
    }

    [Fact(DisplayName = "the JSON file holds the user but never the password")]
    public async Task JsonHasNoPassword()
    {
        Assert.SkipUnless(OperatingSystem.IsMacOS(), "the Keychain test runs on macOS only");
        await using var kc = await TempKeychain.Create();
        var json = Path.Combine(Path.GetTempPath(), "stage-" + Guid.NewGuid().ToString("N") + ".json");
        try
        {
            await SaveOne(kc, json);
            var text = await File.ReadAllTextAsync(json, TestContext.Current.CancellationToken);
            Assert.Contains(User, text, StringComparison.Ordinal);
            Assert.False(text.Contains(Password, StringComparison.Ordinal), "the JSON file must not contain the password");
        }
        finally
        {
            File.Delete(json);
        }
    }

    [Fact(DisplayName = "the store reads the password back and deleting removes the keychain item and the profile")]
    public async Task PasswordReadBackAndDelete()
    {
        Assert.SkipUnless(OperatingSystem.IsMacOS(), "the Keychain test runs on macOS only");
        await using var kc = await TempKeychain.Create();
        var json = Path.Combine(Path.GetTempPath(), "stage-" + Guid.NewGuid().ToString("N") + ".json");
        try
        {
            var store = await AccountStore.Open(new JsonFileStorage(json), new KeychainSecretStore(kc.Service, keychainPath: kc.Path));
            var profile = await store.Save(AccountProfiles.MakeDraft(label: "Stage", user: User, password: Password, domain: "127.0.0.1", portText: "5070"));
            Assert.True(await store.Password(profile.Id) == Password, "the store returns the saved password");
            await store.Delete(profile.Id);
            var (exit, _) = await DirectFind(kc, profile.Id);
            Assert.Equal(44, exit);
            Assert.DoesNotContain(User, await File.ReadAllTextAsync(json, TestContext.Current.CancellationToken), StringComparison.Ordinal);
        }
        finally
        {
            File.Delete(json);
        }
    }
}
