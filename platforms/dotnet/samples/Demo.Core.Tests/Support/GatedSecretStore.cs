using Demo.Core.Kit;

namespace Demo.Core.Tests.Support;

/// <summary>
/// A secret store whose reads can be held pending by hand. TS tests observe "the password read is still pending" through a
/// microtask; C# tasks over completed work continue inline, so a held read is a Task that is not complete yet.
/// </summary>
public sealed class GatedSecretStore(ISecretStore inner) : ISecretStore
{
    private readonly List<(string Account, TaskCompletionSource<string?> Source)> _pending = [];
    private bool _held;

    /// <summary>From now on, Load returns a task that stays pending until Release.</summary>
    public void Hold() => _held = true;

    /// <summary>Completes every held read with what the wrapped store has, and stops holding.</summary>
    public async Task Release()
    {
        _held = false;
        var pending = _pending.ToList();
        _pending.Clear();
        foreach (var (account, source) in pending) source.SetResult(await inner.Load(account));
    }

    public Task<string?> Load(string account)
    {
        if (!_held) return inner.Load(account);
        var source = new TaskCompletionSource<string?>();
        _pending.Add((account, source));
        return source.Task;
    }

    public Task Save(string secret, string account) => inner.Save(secret, account);

    public Task Delete(string account) => inner.Delete(account);
}
