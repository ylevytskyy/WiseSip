namespace Demo.Core.Kit;

/// <summary>Abstraction over secret storage (the keychain on iOS and Android, memory elsewhere and in tests).</summary>
public interface ISecretStore
{
    Task<string?> Load(string account);

    Task Save(string secret, string account);

    Task Delete(string account);
}

public static class Secrets
{
    /// <summary>The keychain service of the Swift sample's Keychain.</summary>
    public const string KeychainService = "WiseSipDemo";
}

/// <summary>Keeps secrets in memory only (ephemeral sessions, the web, tests).</summary>
public class InMemorySecretStore : ISecretStore
{
    private readonly OrderedDictionary<string, string> _storage = new();

    public InMemorySecretStore(IDictionary<string, string>? initial = null)
    {
        if (initial is null) return;
        foreach (var (k, v) in initial) _storage[k] = v;
    }

    public virtual Task<string?> Load(string account) =>
        Task.FromResult(_storage.TryGetValue(account, out var secret) ? secret : null);

    public virtual Task Save(string secret, string account)
    {
        _storage[account] = secret;
        return Task.CompletedTask;
    }

    public virtual Task Delete(string account)
    {
        _storage.Remove(account);
        return Task.CompletedTask;
    }

    /// <summary>A copy of every stored secret.</summary>
    public IReadOnlyDictionary<string, string> AllSecrets => new OrderedDictionary<string, string>(_storage);
}
