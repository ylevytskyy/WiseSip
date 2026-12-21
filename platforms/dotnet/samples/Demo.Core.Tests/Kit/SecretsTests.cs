using Demo.Core.Kit;
using Xunit;

namespace Demo.Core.Tests.Kit;

public class SecretsTests
{
    // describe: secrets
    [Fact(DisplayName = "the memory store loads, saves, overwrites and deletes")]
    public async Task TheMemoryStoreLoadsSavesOverwritesAndDeletes()
    {
        var s = new InMemorySecretStore();
        Assert.Null(await s.Load("a"));
        await s.Save("pw", "a");
        await s.Save("pw2", "a");
        Assert.Equal("pw2", await s.Load("a"));
        await s.Delete("a");
        await s.Delete("a");
        Assert.Null(await s.Load("a"));
        Assert.Empty(s.AllSecrets);
    }

    // Not ported (expo only): "on the web the store is the memory one, and the native module is never loaded"
    // and the native secure-store test (createSecretStore / NativeSecureStore are React Native only).
}
