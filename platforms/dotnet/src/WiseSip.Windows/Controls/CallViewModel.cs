using System.ComponentModel;
using System.Windows.Input;

namespace WiseSip.Windows;

/// <summary>The buttons of a call, in the order they are shown.</summary>
public enum CallControl { Mute, Camera, Hold, Keypad, End }

/// <summary>One button of the call controls: what it says (also its automation name), what it runs, whether it is switched on.</summary>
public sealed record CallButton(CallControl Control, string Title, ICommand Command, bool IsOn);

/// <summary>
/// What a call screen shows and does, with no UI type in it (the content and labels are those of the SwiftUI views of
/// WiseSipUI). It follows a <see cref="Call"/> and, when given one, its <see cref="Phone"/> (mute and camera are the phone's).
/// A command that the Core refuses leaves one line in <see cref="ErrorText"/>; the next command that is accepted clears it.
/// Events are raised on the thread the Call raises them on: the context the phone was made on.
/// </summary>
public sealed class CallViewModel : INotifyPropertyChanged, IDisposable
{
    private readonly Call _call;
    private readonly Phone? _phone;
    private readonly TimeProvider _time;
    private readonly ICommand _mute, _camera, _hold, _keypad, _end;
    private DateTimeOffset? _activeSince;
    private bool _showsKeypad;
    private string? _error;

    public CallViewModel(Call call, Phone? phone = null, TimeProvider? time = null)
    {
        ArgumentNullException.ThrowIfNull(call);
        _call = call;
        _phone = phone;
        _time = time ?? TimeProvider.System;
        _mute = new Relay(_ => Run(() => _phone!.IsMuted = !_phone.IsMuted));
        _camera = new Relay(_ => Run(() => _phone!.IsCameraEnabled = !_phone.IsCameraEnabled));
        _hold = new Relay(_ => Run(() => { if (_call.IsOnHold) _call.Resume(); else _call.Hold(); }));
        _keypad = new Relay(_ => { _showsKeypad = !_showsKeypad; Changed(nameof(ShowsKeypad), nameof(Buttons)); });
        _end = new Relay(_ => Run(_call.HangUp));
        SendDigitCommand = new Relay(digit => Run(() => _call.SendDtmf(digit as string ?? "")));
        AnswerWithVideoCommand = new Relay(_ => Run(() => _call.Answer(video: true)));
        AnswerCommand = new Relay(_ => Run(() => _call.Answer(video: false)));
        DeclineCommand = new Relay(_ => Run(_call.Decline));

        // Subscribe first, then read: a change in between is not lost.
        call.PropertyChanged += OnCallChanged;
        if (phone is not null) phone.PropertyChanged += OnPhoneChanged;
        if (call.State == CallState.Active) _activeSince = _time.GetUtcNow();
    }

    public event PropertyChangedEventHandler? PropertyChanged;

    public string Remote => _call.Remote;

    /// <summary>The line under the name: "Calling…", "Ringing…", "Incoming call", "On hold", the running clock, how the call ended.</summary>
    public string StateText => _call.State switch
    {
        CallState.Calling => "Calling…",
        CallState.Ringing => "Ringing…",
        CallState.Incoming => "Incoming call",
        CallState.Active when _call.IsOnHold => "On hold",
        CallState.Active when _call.IsRemoteOnHold => "Held by the other side",
        CallState.Active => Clock(),
        _ => EndText(_call.End),
    };

    public bool IsEnded => _call.State == CallState.Ended;

    public bool ShowsKeypad => _showsKeypad && !IsEnded; // IsEnded reads the call directly, so an ended call never shows a keypad even before the change handler has run

    /// <summary>The view calls it when the keypad flyout has closed: the keypad is hidden, whatever the state of the call (a call that has ended has no keypad button to press).</summary>
    public void CloseKeypad()
    {
        if (!_showsKeypad) return;
        _showsKeypad = false;
        Changed(nameof(ShowsKeypad), nameof(Buttons));
    }

    public bool IsMuted => _phone?.IsMuted ?? false;

    /// <summary>The buttons to show: none once the call has ended; mute and camera only with a phone, the camera only for a call with video.</summary>
    public IReadOnlyList<CallButton> Buttons
    {
        get
        {
            var buttons = new List<CallButton>(5);
            if (IsEnded) return buttons;
            if (_phone is not null)
            {
                buttons.Add(new CallButton(CallControl.Mute, _phone.IsMuted ? "Unmute" : "Mute", _mute, _phone.IsMuted));
                if (_call.HasVideo)
                {
                    buttons.Add(new CallButton(CallControl.Camera, _phone.IsCameraEnabled ? "Stop video" : "Start video", _camera, !_phone.IsCameraEnabled));
                }
            }
            buttons.Add(new CallButton(CallControl.Hold, _call.IsOnHold ? "Resume" : "Hold", _hold, _call.IsOnHold));
            buttons.Add(new CallButton(CallControl.Keypad, "Keypad", _keypad, _showsKeypad));
            buttons.Add(new CallButton(CallControl.End, "End", _end, false));
            return buttons;
        }
    }

    /// <summary>The keys of the keypad: run with the digit as the parameter.</summary>
    public ICommand SendDigitCommand { get; }

    /// <summary>One line of the refusal of the last command, or null.</summary>
    public string? ErrorText => _error;

    // ---- The incoming-call screen ---------------------------------------------------------------

    public string IncomingSubtitle => _call.HasVideo ? "Incoming video call" : "Incoming call";

    public bool ShowsAnswerWithVideo => _call.HasVideo;

    public ICommand AnswerWithVideoCommand { get; }

    public ICommand AnswerCommand { get; }

    public ICommand DeclineCommand { get; }

    /// <summary>Refreshes the running clock; the view calls it once a second.</summary>
    public void Tick() => Changed(nameof(StateText));

    public void Dispose()
    {
        _call.PropertyChanged -= OnCallChanged;
        if (_phone is not null) _phone.PropertyChanged -= OnPhoneChanged;
    }

    /// <summary>One line for the screen: what a refusal of the Core means to the person.</summary>
    public static string ErrorLine(PhoneError error) => error switch
    {
        PhoneError.WrongState => "Not possible in this state of the call.",
        PhoneError.NoSuchCall => "The call is over.",
        PhoneError.Stopped => "The phone is stopped.",
        PhoneError.NotRegistered => "The phone is not registered.",
        PhoneError.Busy => "The phone is busy.",
        _ => $"The command was refused ({error}).",
    };

    /// <summary>The text of an end: the kind decides; the Core's reason fills in for a kind this package does not know.</summary>
    public static string EndText(CallEnd? end) => end?.Kind switch
    {
        CallEndKind.LocalHangup => "You ended the call",
        CallEndKind.RemoteHangup => "The other side ended the call",
        CallEndKind.Declined or CallEndKind.LocalDeclined => "Declined",
        CallEndKind.Busy => "Busy",
        CallEndKind.NotFound => "Not found",
        CallEndKind.Rejected => end.SipStatus is { } status ? $"Rejected ({status})" : "Rejected",
        CallEndKind.NoAnswer => "No answer",
        CallEndKind.Missed => "Missed",
        CallEndKind.Cancelled => "Cancelled",
        CallEndKind.Network => "Network error",
        CallEndKind.Media => "Media error",
        CallEndKind.InvalidTarget => "Invalid number",
        CallEndKind.MediaTimeout => "No media",
        CallEndKind.SessionExpired => "Session expired",
        CallEndKind.NoAck => "No acknowledgement",
        CallEndKind.RegistrationLost => "Registration lost",
        CallEndKind.PhoneStopped => "Phone stopped",
        null => "Call ended",
        _ => end.Reason.Length == 0 ? "Call ended" : end.Reason,
    };

    private string Clock()
    {
        _activeSince ??= _time.GetUtcNow();
        int total = Math.Max(0, (int)(_time.GetUtcNow() - _activeSince.Value).TotalSeconds);
        return $"{total / 60:00}:{total % 60:00}";
    }

    private void Run(Action command)
    {
        try
        {
            command();
            SetError(null);
        }
        catch (PhoneException refused)
        {
            SetError(ErrorLine(refused.Error));
        }
    }

    private void SetError(string? line)
    {
        if (_error == line) return;
        _error = line;
        Changed(nameof(ErrorText));
    }

    private void OnCallChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (_call.State == CallState.Active) _activeSince ??= _time.GetUtcNow();
        if (IsEnded) _showsKeypad = false; // an ended call has no keypad button; the flyout's Closed must find nothing to toggle
        Changed(nameof(StateText), nameof(Buttons), nameof(IsEnded), nameof(IncomingSubtitle), nameof(ShowsAnswerWithVideo));
    }

    private void OnPhoneChanged(object? sender, PropertyChangedEventArgs e) => Changed(nameof(Buttons), nameof(IsMuted));

    private void Changed(params string[] names)
    {
        PropertyChangedEventHandler? handler = PropertyChanged;
        if (handler is null) return;
        foreach (string name in names) handler(this, new PropertyChangedEventArgs(name));
    }

    private sealed class Relay(Action<object?> run) : ICommand
    {
        public event EventHandler? CanExecuteChanged { add { } remove { } }

        public bool CanExecute(object? parameter) => true;

        public void Execute(object? parameter) => run(parameter);
    }
}
