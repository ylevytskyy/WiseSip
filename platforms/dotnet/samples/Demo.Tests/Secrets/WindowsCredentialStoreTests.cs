using System.Text;
using Demo.Secrets;
using Xunit;

namespace Demo.Tests.Secrets;

public class WindowsCredentialStoreTests
{
    private const string Password = "s3cret-Pa55-w0rd";

    private sealed class FakeApi : ICredentialApi
    {
        public Dictionary<string, (string User, byte[] Blob)> Items { get; } = [];

        public byte[]? Read(string target) => Items.TryGetValue(target, out var i) ? i.Blob : null;

        public void Write(string target, string userName, byte[] blob) => Items[target] = (userName, blob);

        public bool Delete(string target) => Items.Remove(target);
    }

    [Fact(DisplayName = "save writes the password as UTF-16LE bytes under WiseSipDemo/<account> with the account as user name")]
    public async Task SaveWritesUtf16()
    {
        var api = new FakeApi();
        await new WindowsCredentialStore(api).Save(Password, "acc-1");
        var (user, blob) = api.Items["WiseSipDemo/acc-1"];
        Assert.Equal("acc-1", user);
        Assert.True(blob.SequenceEqual(Encoding.Unicode.GetBytes(Password)), "the blob is the UTF-16LE password");
    }

    [Fact(DisplayName = "load decodes the blob and a missing credential is null")]
    public async Task LoadDecodes()
    {
        var api = new FakeApi();
        var store = new WindowsCredentialStore(api);
        Assert.Null(await store.Load("acc-1"));
        await store.Save("ünï-😀", "acc-1");
        Assert.Equal("ünï-😀", await store.Load("acc-1"));
    }

    [Fact(DisplayName = "a custom target prefix is used")]
    public async Task PrefixIsUsed()
    {
        var api = new FakeApi();
        await new WindowsCredentialStore(api, "Test/").Save("x", "a");
        Assert.Contains("Test/a", api.Items.Keys);
    }

    [Fact(DisplayName = "a password over 2560 bytes throws and writes nothing")]
    public async Task OversizeThrows()
    {
        var api = new FakeApi();
        var store = new WindowsCredentialStore(api);
        await store.Save(new string('x', 1280), "ok");
        var e = await Assert.ThrowsAsync<SecretStoreException>(() => store.Save(new string('y', 1281), "big"));
        Assert.False(e.ToString().Contains("yyyy", StringComparison.Ordinal), "the exception text must not hold the password");
        Assert.DoesNotContain("WiseSipDemo/big", api.Items.Keys);
    }

    [Fact(DisplayName = "delete removes the credential and is fine twice")]
    public async Task DeleteIsIdempotent()
    {
        var api = new FakeApi();
        var store = new WindowsCredentialStore(api);
        await store.Save("x", "a");
        await store.Delete("a");
        await store.Delete("a");
        Assert.Empty(api.Items);
    }

    [Fact(DisplayName = "saving an empty password deletes the credential, like the Keychain store")]
    public async Task EmptySaveDeletes()
    {
        var api = new FakeApi();
        var store = new WindowsCredentialStore(api);
        await store.Save("x", "a");
        await store.Save("", "a");
        Assert.Empty(api.Items);
        await store.Save("", "never-saved");
        Assert.Empty(api.Items);
    }

    [Fact(DisplayName = "the native CREDENTIALW struct is 80 bytes on a 64-bit process")]
    public void StructSize()
    {
        Assert.SkipUnless(IntPtr.Size == 8, "layout is for 64-bit");
        Assert.Equal(80, CredentialLayout.Size);
    }

    [Fact(DisplayName = "SecretStores picks a persistent store on macOS and Windows only")]
    public void FactoryPersistence()
    {
        Assert.Equal(OperatingSystem.IsMacOS() || OperatingSystem.IsWindows(), SecretStores.IsPersistent);
        var store = SecretStores.Create();
        Assert.Equal(SecretStores.IsPersistent, store is KeychainSecretStore || store is WindowsCredentialStore);
    }
}
