#if WINDOWS
using Microsoft.Windows.AppNotifications;
using Microsoft.Windows.AppNotifications.Builder;
#endif

namespace WiseSip.Windows;

/// <summary>The two buttons of an incoming-call toast.</summary>
public enum ToastAction { Answer, Decline }

/// <summary>What a toast says: its id (also its tag), who calls, whether the call has video.</summary>
public readonly record struct IncomingCallToast(string Id, string Caller, bool Video);

/// <summary>A button of the toast with that id was pressed.</summary>
public readonly record struct ToastInvocation(string Id, ToastAction Action);

/// <summary>
/// The part of the toasts that is the Windows shell's: showing a toast, removing it, and telling that a button was pressed.
/// It names no Windows type, so the logic of <see cref="IncomingCallToasts"/> is tested with a fake.
/// </summary>
public interface IToastSender
{
    void Show(IncomingCallToast toast);

    void Remove(string id);

    /// <summary>A button of a toast was pressed (raised on any thread).</summary>
    event Action<ToastInvocation>? Invoked;
}

#if WINDOWS
/// <summary>
/// The toasts of the Windows App SDK: an app notification of the incoming-call scenario with the buttons "Answer" and
/// "Decline". It does not call <c>AppNotificationManager.Register</c>: the app does, once, at start-up (the activation
/// flow needs it before anything else). Written from the documentation of <c>AppNotificationBuilder</c>; never run.
/// </summary>
public sealed class AppNotificationToastSender : IToastSender, IDisposable
{
    private const string ActionKey = "action";
    private const string CallKey = "call";

    public AppNotificationToastSender() => AppNotificationManager.Default.NotificationInvoked += OnInvoked;

    public event Action<ToastInvocation>? Invoked;

    public void Show(IncomingCallToast toast)
    {
        AppNotification notification = new AppNotificationBuilder()
            .SetScenario(AppNotificationScenario.IncomingCall)
            .AddText(toast.Caller)
            .AddText(toast.Video ? "Incoming video call" : "Incoming call")
            .AddButton(new AppNotificationButton("Answer").AddArgument(ActionKey, "answer").AddArgument(CallKey, toast.Id))
            .AddButton(new AppNotificationButton("Decline").AddArgument(ActionKey, "decline").AddArgument(CallKey, toast.Id))
            .BuildNotification();
        notification.Tag = toast.Id;
        AppNotificationManager.Default.Show(notification);
    }

    public void Remove(string id) => _ = AppNotificationManager.Default.RemoveByTagAsync(id);

    public void Dispose() => AppNotificationManager.Default.NotificationInvoked -= OnInvoked;

    private void OnInvoked(AppNotificationManager sender, AppNotificationActivatedEventArgs args)
    {
        if (!args.Arguments.TryGetValue(CallKey, out string? id) || !args.Arguments.TryGetValue(ActionKey, out string? action)) return;
        if (action == "answer") Invoked?.Invoke(new ToastInvocation(id, ToastAction.Answer));
        else if (action == "decline") Invoked?.Invoke(new ToastInvocation(id, ToastAction.Decline));
    }
}
#endif
