using System.Text;
using Demo.Core.Kit;

namespace Demo.Secrets;

/// <summary>The Credential Manager calls the store needs (a fake in tests, NativeCredentialApi on Windows).</summary>
public interface ICredentialApi
{
    /// <summary>The blob of the credential, or null when there is none.</summary>
    byte[]? Read(string target);

    void Write(string target, string userName, byte[] blob);

    /// <summary>False when there was no such credential.</summary>
    bool Delete(string target);
}

/// <summary>Generic credentials named "WiseSipDemo/&lt;account&gt;"; the blob is the password as UTF-16LE.</summary>
public sealed class WindowsCredentialStore : ISecretStore
{
    /// <summary>CRED_MAX_CREDENTIAL_BLOB_SIZE.</summary>
    public const int MaxBlobBytes = 2560;

    private readonly ICredentialApi _api;
    private readonly string _prefix;

    public WindowsCredentialStore(ICredentialApi api, string targetPrefix = "WiseSipDemo/")
    {
        _api = api;
        _prefix = targetPrefix;
    }

    public Task<string?> Load(string account)
    {
        var blob = _api.Read(_prefix + account);
        return Task.FromResult(blob is null ? null : Encoding.Unicode.GetString(blob));
    }

    public Task Save(string secret, string account)
    {
        if (secret == "") return Delete(account);
        var blob = Encoding.Unicode.GetBytes(secret);
        if (blob.Length > MaxBlobBytes)
            throw new SecretStoreException($"the password is too long for the Credential Manager ({blob.Length} bytes; the limit is {MaxBlobBytes})");
        _api.Write(_prefix + account, account, blob);
        return Task.CompletedTask;
    }

    public Task Delete(string account)
    {
        _api.Delete(_prefix + account);
        return Task.CompletedTask;
    }
}
