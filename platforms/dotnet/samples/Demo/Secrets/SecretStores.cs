using Demo.Core.Kit;

namespace Demo.Secrets;

/// <summary>A secret store call failed. The message never holds a secret: tool, exit code and a sanitised first stderr line at most.</summary>
public sealed class SecretStoreException : Exception
{
    public SecretStoreException(string message)
        : base(message)
    {
    }

    public SecretStoreException(string message, Exception inner)
        : base(message, inner)
    {
    }
}

public static class SecretStores
{
    /// <summary>True where Create() returns a store that survives the process (the Keychain, the Credential Manager).</summary>
    public static bool IsPersistent => OperatingSystem.IsMacOS() || OperatingSystem.IsWindows();

    /// <summary>The Keychain on macOS, the Credential Manager on Windows, else memory (check <see cref="IsPersistent"/>).</summary>
    public static ISecretStore Create()
    {
        if (OperatingSystem.IsMacOS()) return new KeychainSecretStore();
        if (OperatingSystem.IsWindows()) return new WindowsCredentialStore(new NativeCredentialApi());
        return new InMemorySecretStore();
    }
}
