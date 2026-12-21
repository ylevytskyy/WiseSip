namespace WiseSip.Windows;

/// <summary>
/// For each call that rings on a phone, one toast with the caller, "Answer" and "Decline" (through an
/// <see cref="IToastSender"/>). The toast's buttons reach <see cref="Call.Answer"/> (audio only, as the "Answer" of the
/// call view) and <see cref="Call.Decline"/>; the toast is removed when the call stops ringing, however it ends.
/// </summary>
public sealed class IncomingCallToasts : IDisposable
{
    private readonly IToastSender _sender;
    private readonly bool _ownsSender;
    private readonly object _gate = new();
    // Held around every Show and Remove of the sender (and the bookkeeping that goes with them), so a toast that is
    // being shown is removed after it has appeared, never before. Always taken before _gate.
    private readonly object _toastGate = new();
    private readonly Dictionary<string, Call> _shown = new();
    private readonly CancellationTokenSource _stop = new();
    private readonly Task _loop;
    private bool _disposed;

    public IncomingCallToasts(Phone phone, IToastSender sender, bool ownsSender = false)
    {
        ArgumentNullException.ThrowIfNull(phone);
        ArgumentNullException.ThrowIfNull(sender);
        _sender = sender;
        _ownsSender = ownsSender;
        _sender.Invoked += OnInvoked;
        // The stream is subscribed here, so a call that rings from now on is not missed.
        IAsyncEnumerator<Call> incoming = phone.IncomingCalls.GetAsyncEnumerator(_stop.Token);
        _loop = Task.Run(() => Follow(incoming));
    }

    /// <summary>The id a call's toast has.</summary>
    internal static string IdOf(Call call) => $"wisesip-call-{call.Id}";

    /// <summary>The user part of a SIP address: "2001" of "sip:2001@host", also of "Name &lt;sip:2001@host;x=y&gt;". Without an "@" the address as it is.</summary>
    public static string CallerOf(string remote)
    {
        string address = remote.Trim();
        int open = address.IndexOf('<');
        int close = address.IndexOf('>');
        if (open >= 0 && close > open) address = address[(open + 1)..close];
        foreach (string scheme in new[] { "sips:", "sip:" })
        {
            if (address.StartsWith(scheme, StringComparison.OrdinalIgnoreCase))
            {
                address = address[scheme.Length..];
                break;
            }
        }
        int at = address.IndexOf('@');
        if (at > 0) address = address[..at];
        int parameters = address.IndexOf(';');
        return parameters > 0 ? address[..parameters] : address;
    }

    public void Dispose()
    {
        _stop.Cancel();
        lock (_toastGate)
        {
            Call[] open;
            lock (_gate)
            {
                if (_disposed) return;
                _disposed = true;
                open = _shown.Values.ToArray();
                _shown.Clear();
            }
            _sender.Invoked -= OnInvoked;
            foreach (Call call in open)
            {
                call.PropertyChanged -= OnCallChanged;
                _sender.Remove(IdOf(call));
            }
        }
        if (_ownsSender && _sender is IDisposable disposable) disposable.Dispose();
    }

    private async Task Follow(IAsyncEnumerator<Call> incoming)
    {
        try
        {
            while (await incoming.MoveNextAsync().ConfigureAwait(false)) Track(incoming.Current);
        }
        catch (OperationCanceledException)
        {
        }
        finally
        {
            await incoming.DisposeAsync().ConfigureAwait(false);
        }
    }

    private void Track(Call call)
    {
        string id = IdOf(call);
        lock (_toastGate)
        {
            lock (_gate)
            {
                if (_disposed || !_shown.TryAdd(id, call)) return;
            }
            call.PropertyChanged += OnCallChanged;
            _sender.Show(new IncomingCallToast(id, CallerOf(call.Remote), call.HasVideo));
            OnCallChanged(call, new System.ComponentModel.PropertyChangedEventArgs(nameof(Call.State))); // it may have stopped ringing already
        }
    }

    private void OnCallChanged(object? sender, System.ComponentModel.PropertyChangedEventArgs e)
    {
        if (sender is not Call call || call.State == CallState.Incoming) return;
        string id = IdOf(call);
        lock (_toastGate) // waits for a Show that is under way
        {
            lock (_gate)
            {
                if (!_shown.Remove(id)) return;
            }
            call.PropertyChanged -= OnCallChanged;
            _sender.Remove(id);
        }
    }

    private void OnInvoked(ToastInvocation invocation)
    {
        Call? call;
        lock (_gate) _shown.TryGetValue(invocation.Id, out call);
        if (call is null) return; // the toast outlived its call
        try
        {
            if (invocation.Action == ToastAction.Answer) call.Answer(video: false);
            else call.Decline();
        }
        catch (PhoneException)
        {
            // The call is over, or the phone has stopped: the toast goes with the state change.
        }
    }
}

public static class PhoneToastExtensions
{
    /// <summary>
    /// Shows a toast for each incoming call of the phone. Without a <paramref name="sender"/> the toasts are those of the
    /// Windows App SDK (<c>AppNotificationManager</c>; the app calls <c>AppNotificationManager.Default.Register()</c> at start-up).
    /// Dispose the result to stop.
    /// </summary>
    public static IncomingCallToasts EnableIncomingCallToasts(this Phone phone, IToastSender? sender = null)
    {
        ArgumentNullException.ThrowIfNull(phone);
        if (sender is not null) return new IncomingCallToasts(phone, sender);
#if WINDOWS
        return new IncomingCallToasts(phone, new AppNotificationToastSender(), ownsSender: true);
#else
        throw new PlatformNotSupportedException("The toasts of the Windows App SDK exist on Windows only; pass an IToastSender.");
#endif
    }
}
