using Demo.Core.Phone;

namespace Demo.Tests.Support;

/// <summary>
/// The simulated phone with the making of a phone (Add) held pending by hand, as GatedSecretStore holds a password read: the model
/// then stays "opening" and the sign-in form busy, which the simulated phone alone never shows (it completes every call at once).
/// </summary>
public sealed class GatedPhone(IWiseSipPhone inner) : IWiseSipPhone
{
    private readonly List<(Account Account, TaskCompletionSource<string> Source)> _held = [];
    private bool _holding;

    /// <summary>From now on Add returns a task that stays pending until Release.</summary>
    public void HoldAdds() => _holding = true;

    /// <summary>Makes every held phone and stops holding.</summary>
    public async Task Release()
    {
        _holding = false;
        var held = _held.ToList();
        _held.Clear();
        foreach (var (account, source) in held) source.SetResult(await inner.Add(account));
    }

    public Task<string> Add(Account account)
    {
        if (!_holding) return inner.Add(account);
        var source = new TaskCompletionSource<string>();
        _held.Add((account, source));
        return source.Task;
    }

    public Task CreateAccounts(AccountsOptions options) => inner.CreateAccounts(options);

    public Task<PhoneError?> Stop() => inner.Stop();

    public Task<IReadOnlyList<Account>> List() => inner.List();

    public Task<IReadOnlyList<CallInfo>> Calls() => inner.Calls();

    public Task Remove(string phone) => inner.Remove(phone);

    public Task<string> StartCall(string phone, string target, bool video) => inner.StartCall(phone, target, video);

    public Task Answer(string call, bool video) => inner.Answer(call, video);

    public Task Decline(string call) => inner.Decline(call);

    public Task HangUp(string call) => inner.HangUp(call);

    public Task Hold(string call) => inner.Hold(call);

    public Task Resume(string call) => inner.Resume(call);

    public Task SendDtmf(string call, string digits) => inner.SendDtmf(call, digits);

    public Task Merge(IReadOnlyList<string> calls) => inner.Merge(calls);

    public Task Split(string call) => inner.Split(call);

    public Task Focus(string call) => inner.Focus(call);

    public Task SetMuted(string phone, bool muted) => inner.SetMuted(phone, muted);

    public Task SetCameraEnabled(string phone, bool enabled) => inner.SetCameraEnabled(phone, enabled);

    public Task<CallStats?> Stats(string call) => inner.Stats(call);

    public Action Subscribe(Action<PhoneEvent> listener) => inner.Subscribe(listener);
}
