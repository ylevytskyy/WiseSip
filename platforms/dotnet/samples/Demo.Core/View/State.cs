using Demo.Core.Kit;

namespace Demo.Core.View;

// Everything the sidebar, stage, inspector and incoming overlay show, as one plain value (view/state.ts).
// Peers are raw strings; clock times are shown as given ("21:27:37"); durations are whole seconds.
// RegistrationState and CallStatus are Kit.RegistrationState and Kit.CallState; Direction, CallPhase, CallMode,
// CallAction, LogKind and Transport are the shared enums.

/// <summary>One switched-on account (Swift AccountSession) in list order.</summary>
public sealed record AccountView(
    string Id,
    string Label,
    string User,
    string Domain,
    int Port,
    Transport Transport,
    /// <summary>The second line of its card, as drawn ("1171 · UDP").</summary>
    string Subtitle,
    RegistrationState Registration,
    /// <summary>Clock time of the registration, for the account menu.</summary>
    string? RegisteredAt = null);

/// <summary>A profile choice of the sign-in form's picker.</summary>
public sealed record SignInProfileView(string Id, string Label);

/// <summary>The form shown while nothing is registered (Swift SignInCard).</summary>
public sealed record SignInView(
    string User,
    string Password,
    string Server,
    string PortText,
    bool Tcp,
    bool Busy,
    bool CanRegister,
    string? Failure,
    IReadOnlyList<SignInProfileView> Profiles,
    string? SelectedProfileId,
    /// <summary>Accounts exist but none is switched on.</summary>
    bool NoneOn)
{
    private bool PrintMembers(System.Text.StringBuilder b)
    {
        b.Append($"User = {User}, Password = ***, Server = {Server}, PortText = {PortText}, Tcp = {Tcp}, Busy = {Busy}, CanRegister = {CanRegister}, Failure = {Failure}, Profiles = {Profiles}, SelectedProfileId = {SelectedProfileId}, NoneOn = {NoneOn}");
        return true;
    }
}

/// <summary>The editable fields of the sign-in form; a null member is left as it is.</summary>
public sealed record SignInFields(string? User = null, string? Password = null, string? Server = null, string? PortText = null, bool? Tcp = null)
{
    private bool PrintMembers(System.Text.StringBuilder b)
    {
        b.Append($"User = {User}, Password = {(Password is null ? "null" : "***")}, Server = {Server}, PortText = {PortText}, Tcp = {Tcp}");
        return true;
    }
}

/// <summary>One saved profile in the account editor's list (Swift AccountEditorView.profileRow).</summary>
public sealed record EditorProfileView(
    string Id,
    /// <summary>The label, else user@domain.</summary>
    string Label,
    /// <summary>"1171@127.0.0.1:5070 · UDP".</summary>
    string Subtitle,
    /// <summary>The register switch.</summary>
    bool On,
    RegistrationState Registration,
    /// <summary>The account of this profile is in a call: it cannot be saved, deleted or switched off.</summary>
    bool Busy,
    bool CanModify,
    AccountProfile Profile);

/// <summary>The account editor sheet while it is open; the draft, the selection and the errors are the sheet's own.</summary>
public sealed record AccountEditorView(
    /// <summary>Launched with account flags: the saved profiles cannot be changed.</summary>
    bool Ephemeral,
    IReadOnlyList<EditorProfileView> Profiles);

/// <summary>Why a save did not produce a saved profile (Swift AccountSaveError).</summary>
public abstract record AccountSaveError
{
    private AccountSaveError() { }

    public sealed record Invalid(IReadOnlyList<AccountValidationError> Errors) : AccountSaveError;
    public sealed record Refused(AccountRefusal Reason) : AccountSaveError;
    public sealed record Storage : AccountSaveError;
}

public abstract record SaveResult
{
    private SaveResult() { }

    public sealed record Ok(AccountProfile Profile) : SaveResult;
    public sealed record Failure(AccountSaveError Error) : SaveResult;
}

public sealed record DialerView(
    string Target,
    /// <summary>DTMF digits sent in this call.</summary>
    string SentDigits,
    /// <summary>The account the dialer calls from; the picker shows with two or more accounts.</summary>
    string? FromAccountId,
    bool CanCall,
    /// <summary>Test pattern and tone (true) or camera and microphone (false).</summary>
    bool SyntheticSource,
    bool CanChangeSource);

public abstract record CallOutcome
{
    private CallOutcome() { }

    public sealed record Answered(double Seconds) : CallOutcome;
    public sealed record Missed : CallOutcome;
    public sealed record Declined : CallOutcome;
    public sealed record Cancelled : CallOutcome;
    public sealed record Failed(string Why) : CallOutcome;
}

public sealed record RecentView(
    int Id,
    string Peer,
    Direction Direction,
    bool Video,
    /// <summary>Clock time the call started.</summary>
    string Time,
    CallOutcome Outcome);

/// <summary>One call of one account (Swift CallRow); Actions is what the board allows for it.</summary>
public sealed record CallRowView(
    string Id,
    string AccountLabel,
    string Peer,
    Direction Direction,
    CallPhase Phase,
    CallMode Mode,
    bool RemoteHeld,
    bool Video,
    /// <summary>The phone's id of this call (what a native video view is given); null for a call nobody made (the preview calls).</summary>
    string? CallId,
    /// <summary>Seconds since it was answered; null while it rings.</summary>
    int? ElapsedSeconds,
    IReadOnlyList<CallAction> Actions);

/// <summary>One entry per call of the tile layout, with whether its picture has arrived.</summary>
public sealed record CallTile(string Id, bool HasPicture);

public sealed record CallView(
    CallState Status,
    /// <summary>The focus call's far end (raw), for the stage's name and avatar.</summary>
    string? Peer,
    /// <summary>Seconds the focus call has run, for the header clock.</summary>
    int? ElapsedSeconds,
    IReadOnlyList<CallRowView> Rows,
    string? FocusId,
    bool CanMerge,
    /// <summary>Two or more active video calls draw as tiles.</summary>
    IReadOnlyList<CallTile> Tiles,
    bool Muted,
    bool CameraEnabled,
    /// <summary>The call sends the test pattern (self view shows a placeholder).</summary>
    bool SyntheticCall,
    bool HasRemotePicture,
    /// <summary>Loudness of the far end, 0 to 1; draws a halo.</summary>
    double RemoteLevel,
    /// <summary>The Core's report line of the last answered call.</summary>
    string? LastReport);

/// <summary>One sample of the rates the inspector charts (Swift StatsRates).</summary>
public sealed record RatePoint(double Second, double VideoKbitOut, double FpsIn, double FpsOut, double AudioPacketsIn, double LossPercent);

public sealed record CallCounters(
    long AudioRtpSent,
    long AudioRtpReceived,
    long AudioRtpLost,
    long VideoRtpSent,
    long VideoRtpReceived,
    long VideoFramesEncoded,
    long VideoFramesDecoded,
    long VideoKeyframesSent,
    long VideoPliSent,
    long VideoPliReceived,
    long VideoBytesSent);

/// <summary>The running call in numbers; absent when no call is active (the inspector then shows the media card).</summary>
public sealed record StatsView(
    IReadOnlyList<RatePoint> Rates,
    /// <summary>Lost audio packets as a share of all due; null before the first sample.</summary>
    double? TotalLossPercent,
    CallCounters? Counters);

public sealed record LogEntryView(int Id, string Time, LogKind Kind, string Text);

/// <summary>Key is an L10nKey and Symbol an IconName, both plain strings in the Core.</summary>
public sealed record ToastView(string Key, IReadOnlyList<string> Args, string Symbol);

/// <summary>
/// What the views' buttons do, as one object passed with the state. A call is named by the id of its row (the
/// user@domain of its account), a past call by the id of its RecentView.
/// </summary>
public interface IActions
{
    /// <summary>The number line of the dialer.</summary>
    void SetTarget(string text);
    /// <summary>A key of the keypad: a tone while a call is active, else a digit on the number line.</summary>
    void TypeKey(string key);
    /// <summary>The delete key of the number line.</summary>
    void Backspace();
    /// <summary>The Video (true) or Audio (false) button.</summary>
    void Call(bool video);
    /// <summary>The "Call from" choice: an account id (AccountView.Id).</summary>
    void SetDialFrom(string accountId);
    /// <summary>The source switch: the test pattern and tone (true) or the camera and microphone (false).</summary>
    void SetSyntheticSource(bool on);
    void Answer(string callId, bool video);
    void Decline(string callId);
    /// <summary>End or Cancel; no id means the call the stage shows.</summary>
    void HangUp(string? callId = null);
    void Hold(string callId);
    void Resume(string callId);
    /// <summary>Holds the call the stage shows, or gives a held one the focus back.</summary>
    void ToggleHold();
    void Merge();
    void Split(string callId);
    void ToggleMute();
    void ToggleCamera();
    /// <summary>Calls the far end of an earlier call again.</summary>
    void Redial(int recordId);
    void ToggleSidebar();
    void ToggleInspector();
    /// <summary>The trash button of the events log.</summary>
    void ClearLog();
    /// <summary>Unregister in the account menu: every account goes offline (one with a call stays).</summary>
    void Unregister();
    /// <summary>Edits the sign-in form's fields.</summary>
    void SetSignIn(SignInFields fields);
    /// <summary>The sign-in form's Register button: saves the form's account and registers it.</summary>
    void Register();
    /// <summary>The sign-in form's profile picker: fills the form from a saved profile.</summary>
    void SelectSignInProfile(string profileId);
    /// <summary>"Connecting... Cancel": stops the registrations under way.</summary>
    void CancelRegister();
    /// <summary>The "..." button of the account card.</summary>
    void OpenAccountEditor();
    void CloseAccountEditor();
    /// <summary>The register switch of a saved profile.</summary>
    void SetRegister(string profileId, bool on);
    Task<SaveResult> SaveProfile(AccountDraft draft);
    Task DeleteProfile(string profileId);
    /// <summary>The saved password of a profile; empty when there is none.</summary>
    Task<string> LoadPassword(string profileId);
}

public static class ViewStates
{
    /// <summary>Swift isCallIdle: no account has a call.</summary>
    public static bool IsCallIdle(CallView call) => call.Rows.Count == 0;

    /// <summary>Swift isCallActive: the call the stage shows is answered (the status of a preview call, which has no phone, says idle).</summary>
    public static bool IsCallActive(CallView call) => call.Rows.FirstOrDefault(r => r.Id == call.FocusId)?.Phase == CallPhase.Active;
}

/// <summary>Buttons that do nothing: a view shown on its own has no model behind it.</summary>
public sealed class NoActions : IActions
{
    public void SetTarget(string text) { }
    public void TypeKey(string key) { }
    public void Backspace() { }
    public void Call(bool video) { }
    public void SetDialFrom(string accountId) { }
    public void SetSyntheticSource(bool on) { }
    public void Answer(string callId, bool video) { }
    public void Decline(string callId) { }
    public void HangUp(string? callId = null) { }
    public void Hold(string callId) { }
    public void Resume(string callId) { }
    public void ToggleHold() { }
    public void Merge() { }
    public void Split(string callId) { }
    public void ToggleMute() { }
    public void ToggleCamera() { }
    public void Redial(int recordId) { }
    public void ToggleSidebar() { }
    public void ToggleInspector() { }
    public void ClearLog() { }
    public void Unregister() { }
    public void SetSignIn(SignInFields fields) { }
    public void Register() { }
    public void SelectSignInProfile(string profileId) { }
    public void CancelRegister() { }
    public void OpenAccountEditor() { }
    public void CloseAccountEditor() { }
    public void SetRegister(string profileId, bool on) { }
    public Task<SaveResult> SaveProfile(AccountDraft draft) => Task.FromResult<SaveResult>(new SaveResult.Failure(new AccountSaveError.Storage()));
    public Task DeleteProfile(string profileId) => Task.CompletedTask;
    public Task<string> LoadPassword(string profileId) => Task.FromResult("");
}

public sealed record ViewState(
    ViewState.WindowState Window,
    /// <summary>The registration of the focus or dialling account: the badge by the brand mark.</summary>
    RegistrationState Registration,
    bool IsRegistered,
    IReadOnlyList<AccountView> Accounts,
    SignInView SignIn,
    DialerView Dialer,
    ViewState.RecentsView Recents,
    CallView Call,
    StatsView? Stats,
    IReadOnlyList<LogEntryView> Log,
    ToastView? Toast,
    /// <summary>Present while the account editor sheet is open.</summary>
    AccountEditorView? AccountEditor)
{
    public sealed record WindowState(bool ShowSidebar, bool ShowInspector);

    public sealed record RecentsView(IReadOnlyList<RecentView> Records, int MissedCount);
}
