using System.Collections.Concurrent;
using Demo.Core.Phone;
using Sdk = WiseSip;

namespace Demo.Native;

/// <summary>
/// IWiseSipPhone over ONE WiseSip.Accounts (the Bridge: several phones, one microphone and speaker). The SDK's events come on pool
/// threads; every one reaches the listeners through the context captured at construction, in order. A call is named
/// "user@domain#sdkId" for as long as it lives. Never logs, formats or throws with an account: only the model's redacting record is printed.
/// </summary>
public sealed class WiseSipAccountsPhone : IWiseSipPhone, IPhoneFaultSource
{
    private static readonly TimeSpan ReaderGrace = TimeSpan.FromSeconds(5);

    private readonly Func<MediaMode, Sdk.Accounts> _factory;
    private readonly SynchronizationContext? _context;
    private readonly ConcurrentDictionary<string, Sdk.Call> _calls = new();
    private readonly List<Action<PhoneEvent>> _listeners = [];
    private readonly object _listenerGate = new();
    private Sdk.Accounts? _accounts;
    private Task _reader = Task.CompletedTask;

    public WiseSipAccountsPhone(Func<MediaMode, Sdk.Accounts> factory, SynchronizationContext? context)
    {
        _factory = factory;
        _context = context;
    }

    /// <summary>A listener threw, or the event stream failed; the reader goes on.</summary>
    public event Action<Exception>? Fault;

    private void Raise(Exception e) => Fault?.Invoke(e);

    // MARK: Accounts

    public Task CreateAccounts(AccountsOptions options) => Run(() =>
    {
        if (_accounts is not null) throw new PhoneException(PhoneError.InvalidArgument);
        var accounts = _factory(options.Media);
        _accounts = accounts;
        _reader = ReadEvents(accounts);
    });

    public async Task<PhoneError?> Stop()
    {
        var accounts = _accounts;
        if (accounts is null) return null;
        _accounts = null;
        PhoneError? result = null;
        try
        {
            await accounts.StopAsync().ConfigureAwait(false);
        }
        catch (Sdk.PhoneException e)
        {
            result = SdkMapping.Error(e.Error);
        }
        catch (Exception e) when (IsLibraryFailure(e))
        {
            result = PhoneError.AbiMismatch;
        }
        try
        {
            await _reader.WaitAsync(ReaderGrace).ConfigureAwait(false); // the events of the stop reach the listeners first
        }
        catch (TimeoutException)
        {
        }
        _calls.Clear();
        return result;
    }

    public Task<IReadOnlyList<Account>> List() => Run<IReadOnlyList<Account>>(() =>
        Live().List.Select(SdkMapping.FromSdk).ToList());

    public Task<IReadOnlyList<CallInfo>> Calls() => Run<IReadOnlyList<CallInfo>>(() =>
    {
        var result = new List<CallInfo>();
        foreach (var phone in Live().Phones)
        {
            var key = SdkMapping.PhoneKey(phone.Account!);
            foreach (var call in phone.Calls)
            {
                _calls[SdkMapping.CallId(key, call.Id)] = call;
                result.Add(SdkMapping.Info(key, call));
            }
        }
        return result;
    });

    public Task<string> Add(Account account) => Run(() =>
    {
        var phone = Live().Add(SdkMapping.ToSdk(account));
        return SdkMapping.PhoneKey(phone.Account!);
    });

    public async Task Remove(string phone)
    {
        var accounts = Live();
        var found = accounts.Phones.FirstOrDefault(p => SdkMapping.PhoneKey(p.Account!) == phone);
        if (found?.Account is null) return;
        try
        {
            await accounts.RemoveAsync(found.Account).ConfigureAwait(false);
        }
        catch (Exception e) when (e is Sdk.PhoneException or Sdk.WiseSipException)
        {
            throw Translate(e);
        }
    }

    // MARK: Calls

    public Task<string> StartCall(string phone, string target, bool video) => Run(() =>
    {
        var found = PhoneFor(phone);
        var call = found.StartCall(target, video);
        var id = SdkMapping.CallId(phone, call.Id);
        _calls[id] = call;
        return id;
    });

    public Task Answer(string call, bool video) => Run(() => CallFor(call).Answer(video));
    public Task Decline(string call) => Run(() => CallFor(call).Decline());
    public Task HangUp(string call) => Run(() => CallFor(call).HangUp());
    public Task Hold(string call) => Run(() => { var c = CallFor(call); Live().Hold(c); });
    public Task Resume(string call) => Run(() => CallFor(call).Resume());
    public Task SendDtmf(string call, string digits) => Run(() => CallFor(call).SendDtmf(digits));
    public Task Merge(IReadOnlyList<string> calls) => Run(() => { var list = calls.Select(CallFor).ToList(); Live().Merge(list); });
    public Task Split(string call) => Run(() => { var c = CallFor(call); Live().Split(c); });
    public Task Focus(string call) => Run(() => { var c = CallFor(call); Live().Focus(c); });
    public Task SetMuted(string phone, bool muted) => Run(() => { PhoneFor(phone).IsMuted = muted; });
    public Task SetCameraEnabled(string phone, bool enabled) => Run(() => { PhoneFor(phone).IsCameraEnabled = enabled; });

    public async Task<CallStats?> Stats(string call)
    {
        if (!_calls.TryGetValue(call, out var found)) return null;
        try
        {
            var stats = await found.GetStatsAsync().ConfigureAwait(false);
            return stats is null ? null : SdkMapping.Stats(stats);
        }
        catch (Exception e) when (e is Sdk.PhoneException or Sdk.WiseSipException)
        {
            throw Translate(e);
        }
    }

    public Action Subscribe(Action<PhoneEvent> listener)
    {
        lock (_listenerGate)
        {
            if (!_listeners.Contains(listener)) _listeners.Add(listener);
        }
        return () => { lock (_listenerGate) _listeners.Remove(listener); };
    }

    // MARK: Events

    private async Task ReadEvents(Sdk.Accounts accounts)
    {
        try
        {
            await foreach (var ev in accounts.Events.ConfigureAwait(false))
            {
                PhoneEvent? mapped;
                try
                {
                    mapped = SdkMapping.Event(ev); // read now: the call's fields are those of this event, not of a later one
                }
                catch (Exception e)
                {
                    Raise(e);
                    continue;
                }
                if (mapped is null) continue;
                if (ev.Call is { } call) _calls[SdkMapping.CallId(SdkMapping.PhoneKey(ev.Account), call.Id)] = call; // known before any listener acts on it
                Deliver(mapped);
            }
        }
        catch (Exception e)
        {
            Raise(e);
        }
    }

    private void Deliver(PhoneEvent ev)
    {
        if (_context is null) Dispatch(ev);
        else _context.Post(_ => Dispatch(ev), null);
    }

    private void Dispatch(PhoneEvent ev)
    {
        Action<PhoneEvent>[] snapshot;
        lock (_listenerGate) snapshot = _listeners.ToArray();
        foreach (var listener in snapshot)
        {
            try
            {
                listener(ev);
            }
            catch (Exception e)
            {
                Raise(e);
            }
        }
        // A call is forgotten only after its ending has been delivered.
        if (ev is PhoneEvent.CallEvent { Call: { State: CallState.Ended, Id: var id } }) _calls.TryRemove(id, out _);
    }

    // MARK: Helpers

    private Sdk.Accounts Live() => _accounts ?? throw new PhoneException(PhoneError.Stopped);

    private Sdk.Phone PhoneFor(string phone) =>
        Live().Phones.FirstOrDefault(p => SdkMapping.PhoneKey(p.Account!) == phone) ?? throw new PhoneException(PhoneError.InvalidArgument);

    private Sdk.Call CallFor(string call) =>
        _calls.TryGetValue(call, out var found) ? found : throw new PhoneException(PhoneError.NoSuchCall);

    private static bool IsLibraryFailure(Exception e) =>
        e is Sdk.WiseSipException or DllNotFoundException or BadImageFormatException or EntryPointNotFoundException;

    /// <summary>The model's exception for the SDK's. The message names the error only, never an account.</summary>
    private static Exception Translate(Exception e) => e switch
    {
        Sdk.PhoneException p => new PhoneException(SdkMapping.Error(p.Error)),
        _ when IsLibraryFailure(e) => new PhoneException(PhoneError.AbiMismatch),
        _ => e,
    };

    private static Task Run(Action body) => Run<object?>(() => { body(); return null; });

    private static Task<T> Run<T>(Func<T> body)
    {
        try
        {
            return Task.FromResult(body());
        }
        catch (Exception e) when (e is Sdk.PhoneException or Sdk.WiseSipException or DllNotFoundException or BadImageFormatException or EntryPointNotFoundException)
        {
            return Task.FromException<T>(Translate(e));
        }
        catch (Exception e)
        {
            return Task.FromException<T>(e);
        }
    }
}
