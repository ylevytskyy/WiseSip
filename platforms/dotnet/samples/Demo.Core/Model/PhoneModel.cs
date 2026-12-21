using System.Globalization;
using System.Text.RegularExpressions;
using Demo.Core.Kit;
using Demo.Core.Phone;
using CallState = Demo.Core.Kit.CallState;
using KitEvent = Demo.Core.Kit.PhoneEvent;
using PhoneEvent = Demo.Core.Phone.PhoneEvent;

namespace Demo.Core.Model;

/// <summary>A short notice over the stage; it leaves by itself. The view resolves Key with the localizer (Swift Toast).</summary>
public sealed record Toast(int Id, string Symbol, string Key, IReadOnlyList<string> Args);

/// <summary>One line of the event log (Swift LogEntry).</summary>
public sealed record LogEntry(int Id, DateTimeOffset Date, LogKind Kind, string Text);

/// <summary>What the app is asked for before a call (TS requestAccess's 'audio' | 'video').</summary>
public enum AccessKind { Audio, Video }

/// <param name="Phone">The phone the model drives: the simulated one, or the native module.</param>
/// <param name="Launch">What the command line (or the address) said; none means a plain launch.</param>
/// <param name="Store">The saved accounts; default: empty and in memory. Ignored (an ephemeral store is made) when the launch gave accounts.</param>
/// <param name="Clock">Time and timers: the log's clock times, the toast's 4 s, the stats poll's 1 s.</param>
/// <param name="RequestAccess">Whether the app has the microphone or the camera (Swift asks AVFoundation). Default: both are granted.</param>
/// <param name="FarEndLevel">How loud the far end is (0 to 1) while the focus call is active and not held. Default 0.</param>
public sealed record PhoneModelOptions(
    IWiseSipPhone Phone,
    LaunchOptions? Launch = null,
    AccountStore? Store = null,
    IClock? Clock = null,
    Func<AccessKind, Task<bool>>? RequestAccess = null,
    double FarEndLevel = 0);

/// <summary>
/// The state and rules of the demo window, ported from the Swift PhoneModel through model/phoneModel.ts. It drives an
/// IWiseSipPhone and tells every change to its subscribers; ViewStateMapper.ToViewState reads it. This file holds TS lines
/// 1-348, 615-651, 662-694, 874-894 and 1071-1149; PhoneModel.Calls.cs, PhoneModel.Accounts.cs and PhoneModelActions.cs the rest.
/// </summary>
public sealed partial class PhoneModel
{
    private const int MaxLog = 500;

    [GeneratedRegex(@"^[+]?[0-9]+\z", RegexOptions.CultureInvariant)]
    private static partial Regex PortTextPattern();

    public LaunchOptions Options { get; }
    public AccountStore AccountStore { get; }
    public IClock Clock { get; }
    public IWiseSipPhone Phone { get; }

    // Sign-in form: the selected profile, or the CLI account.
    public string User { get; set; } = "";
    public string Password { get; set; } = "";
    public string Server { get; set; } = "";
    public string PortText { get; set; } = "5060";
    public bool Tcp { get; set; }
    public string OutboundProxy { get; set; } = "";

    private List<AccountSession> _sessions = [];

    /// <summary>One per switched-on account, in the order they were switched on.</summary>
    public IReadOnlyList<AccountSession> Sessions => _sessions;

    /// <summary>The calls of all accounts, one row per account with a call.</summary>
    public CallBoard Board { get; } = new();

    private List<LogEntry> _logEntries = [];
    public IReadOnlyList<LogEntry> LogEntries => _logEntries;

    private readonly HashSet<string> _opening = [];

    /// <summary>Accounts switched on whose phone is not made yet (password read, previous Accounts stopping).</summary>
    public IReadOnlySet<string> Opening => _opening;

    public string DialTarget { get; set; } = "";
    public bool IsMuted { get; set; }
    public bool IsCameraEnabled { get; set; } = true;

    private readonly HashSet<string> _startingCalls = [];

    /// <summary>Accounts whose call or answer waits for the camera and microphone permission.</summary>
    public IReadOnlySet<string> StartingCalls => _startingCalls;

    /// <summary>The call sends the test pattern and tone, not the camera and microphone.</summary>
    public bool CallIsSynthetic { get; set; }

    /// <summary>The counters of the focus call at the last poll; null before the first.</summary>
    public CallStats? Stats { get; set; }

    public StatsHistory StatsHistory { get; set; } = new();

    /// <summary>The digits sent as tones in the running call.</summary>
    public string SentDigits { get; set; } = "";

    private readonly HashSet<string> _pictures = [];

    /// <summary>Accounts whose active call has shown its first picture (the phone has decoded a frame of it).</summary>
    public IReadOnlySet<string> Pictures => _pictures;

    /// <summary>The Core's report line of the last answered call.</summary>
    public string? LastReport { get; set; }

    public Toast? Toast { get; set; }

    /// <summary>How loud the far end is, 0 to 1.</summary>
    public double RemoteLevel { get; set; }

    public bool UseSyntheticSource { get; set; }
    public bool ShowSidebar { get; set; } = true;
    public bool ShowInspector { get; set; } = true;

    /// <summary>Every finished call of every account, with ids of its own.</summary>
    public CallHistory AllCalls { get; } = new();

    /// <summary>The status before any phone, or after the last one went.</summary>
    public PhoneStatus FallbackStatus { get; set; } = new();

    /// <summary>The form's saved password is still being read; registering now would send, and save, an empty one.</summary>
    public bool IsLoadingPassword { get; set; }

    /// <summary>The account editor sheet is open (Swift showAccountEditor).</summary>
    public bool ShowAccountEditor { get; set; }

    /// <summary>Bumped by every change; what a view subscribes to.</summary>
    public int Version { get; private set; }

    private readonly List<Action> _listeners = [];
    private int _nextLogId;
    private Task? _accountsMade;
    private readonly Dictionary<string, Task> _removals = [];
    private List<PhoneEvent> _early = [];
    private int _nextToastId;
    private object? _toastTimer;
    private readonly HashSet<string> _previewKeys = [];

    // Read or written only by the bodies of PhoneModel.Calls.cs (P2) and PhoneModel.Accounts.cs (P3) until those slices land.
#pragma warning disable CS0169, CS0414, CS0649
    private int _passwordLoadGeneration;
    private Task? _accountsStopping;
    private bool _shuttingDown;

    /// <summary>The call whose stats are polled.</summary>
    private string? _mediaCall;
    private object? _poll;
    private bool _autoCallDone;
    private readonly double _farEndLevel;
    private readonly Func<AccessKind, Task<bool>> _requestAccess;

    /// <summary>The Accounts was made with the test pattern and tone; set with it.</summary>
    private bool _phoneIsSynthetic;
#pragma warning restore CS0169, CS0414, CS0649

    private PhoneModel(PhoneModelOptions options, AccountStore store)
    {
        Options = options.Launch ?? Launch.DefaultLaunchOptions();
        AccountStore = store;
        Clock = options.Clock ?? new SystemClock(SynchronizationContext.Current);
        Phone = options.Phone;
        _requestAccess = options.RequestAccess ?? (_ => Task.FromResult(true));
        _farEndLevel = options.FarEndLevel;
        UseSyntheticSource = Options.Synthetic;
        Actions = new PhoneModelActions(this);
    }

    /// <summary>Swift PhoneModel.init(options:); asynchronous since the stores are.</summary>
    public static async Task<PhoneModel> Create(PhoneModelOptions options)
    {
        var launch = options.Launch ?? Launch.DefaultLaunchOptions();
        // CLI account flags make an ephemeral session: its store must not read, migrate or persist the saved profiles and secrets.
        var store = launch.IsEphemeral
            ? AccountStore.Ephemeral()
            : options.Store ?? await AccountStore.Open(new MemoryStorage(), new InMemorySecretStore());
        var model = new PhoneModel(options, store);
        await model.Start();
        return model;
    }

    private async Task Start()
    {
        Phone.Subscribe(Route);
        if (IsEphemeralCLISession) await SeedCLIAccounts();
        LoadAccount();
        Log("WiseSipDemo started");
        // --auto-register with no account switched on registers the first one, for this launch only.
        var atLaunch = IsEphemeralCLISession
            ? AccountStore.SwitchedOn
            : AccountStore.ProfilesToRegisterAtLaunch(Options.AutoRegister);
        foreach (var profile in atLaunch)
        {
            if (!AccountStore.IsDuplicateOfEarlier(profile.Id)) SwitchOn(profile);
        }
        Notify();
    }

    public bool IsEphemeralCLISession => Options.IsEphemeral;

    // MARK: Observation

    public Action Subscribe(Action listener)
    {
        if (!_listeners.Contains(listener)) _listeners.Add(listener);
        return () => _listeners.Remove(listener);
    }

    public void Notify()
    {
        Version += 1;
        foreach (var listener in _listeners.ToList()) listener();
    }

    // MARK: Time

    public DateTimeOffset Now() => DateTimeOffset.FromUnixTimeMilliseconds((long)Math.Truncate(Clock.Now()));

    /// <summary>Hours, minutes and seconds, local, two digits each (Swift PhoneModel.time).</summary>
    public static string Time(DateTimeOffset date) => date.ToLocalTime().ToString("HH:mm:ss", CultureInfo.InvariantCulture);

    // MARK: Log

    public void Log(string text, LogKind kind = LogKind.Info)
    {
        _logEntries.Add(new LogEntry(_nextLogId, Now(), kind, text));
        _nextLogId += 1;
        if (_logEntries.Count > MaxLog) _logEntries.RemoveRange(0, _logEntries.Count - MaxLog);
        Notify();
    }

    // MARK: Account

    /// <summary>The CLI accounts, in the order given, in the ephemeral store; switched on only with --auto-register.</summary>
    private async Task SeedCLIAccounts()
    {
        foreach (var account in Options.CliAccounts)
        {
            var draft = AccountProfiles.MakeDraft(
                user: account.User,
                password: account.Password,
                domain: Options.Server ?? "",
                portText: (Options.Port ?? 5060).ToString(CultureInfo.InvariantCulture),
                transport: Options.Tcp == true ? Transport.Tcp : Transport.Udp,
                register: Options.AutoRegister);
            try
            {
                await AccountStore.Save(draft);
            }
            catch (Exception error)
            {
                Log($"account {account.User} left out: {Describe(error)}", LogKind.Warning);
            }
        }
    }

    /// <summary>The saved profile the sign-in form starts from: the first one switched on, else the first.</summary>
    private AccountProfile? FormProfile => AccountStore.SwitchedOn.FirstOrDefault() ?? AccountStore.Profiles.FirstOrDefault();

    private void LoadAccount()
    {
        if (IsEphemeralCLISession)
        {
            User = Options.User ?? "";
            Password = Options.Password ?? "";
            Server = Options.Server ?? "";
            PortText = Options.Port is { } port ? port.ToString(CultureInfo.InvariantCulture) : "5060";
            Tcp = Options.Tcp ?? false;
            OutboundProxy = "";
            return;
        }
        var profile = FormProfile;
        User = profile?.User ?? "";
        Password = "";
        Server = profile?.Domain ?? "";
        PortText = profile is not null ? profile.Port.ToString(CultureInfo.InvariantCulture) : "5060";
        Tcp = profile?.Transport == Transport.Tcp;
        OutboundProxy = profile?.OutboundProxy ?? "";
    }

    // MARK: Registration

    /// <summary>Reads the profile's password, then makes its phone.</summary>
    private void SwitchOn(AccountProfile profile)
    {
        var key = KeyOf(profile);
        if (_opening.Contains(key) || _sessions.Any(s => s.Key == key)) return;
        _opening.Add(key);
        _ = ReadPasswordAndOpen(profile, key);
    }

    /// <summary>The body of switchOn's fire-and-forget async block (TS 268-275).</summary>
    private async Task ReadPasswordAndOpen(AccountProfile profile, string key)
    {
        string? saved;
        try
        {
            saved = await AccountStore.Password(profile.Id);
        }
        catch
        {
            saved = null;
        }
        var password = saved ?? "";
        if (!_opening.Contains(key))
        {
            RetireAccountsIfUnused();
            return;
        }
        await OpenNow(ToAccount(AccountProfiles.MakePhoneAccount(profile, password)), profile.Id, AccountProfiles.ProfileDisplayName(profile));
    }

    /// <summary>Makes the phone of account in the one Accounts (made now if there is none), and follows it.</summary>
    private async Task OpenNow(Account account, string? profileId, string label)
    {
        var key = KeyOf(account);
        _opening.Add(key);
        // The previous Accounts stops first, and a phone of the same account leaves first.
        if (_accountsStopping is not null) await _accountsStopping;
        if (_removals.TryGetValue(key, out var removal)) await removal;
        if (!_opening.Contains(key) || _shuttingDown || _sessions.Any(s => s.Key == key))
        {
            _opening.Remove(key);
            RetireAccountsIfUnused();
            return;
        }
        await MakeSession(account, profileId, label);
    }

    private async Task MakeSession(Account account, string? profileId, string label)
    {
        var key = KeyOf(account);
        try
        {
            await EnsureAccounts();
            await Phone.Add(account);
            if (!_opening.Contains(key) || _shuttingDown)
            {
                // Switched off while the phone was being made.
                await Quietly(Phone.Remove(key));
                _opening.Remove(key);
                RetireAccountsIfUnused();
                return;
            }
            var session = new AccountSession(profileId, label, account, Now);
            session.OnEvent = Handle;
            session.OnChange = _ => RefreshBoard();
            _sessions.Add(session);
            // The switches may have been set while there was no phone to tell.
            _ = Quietly(Phone.SetMuted(key, IsMuted));
            _ = Quietly(Phone.SetCameraEnabled(key, IsCameraEnabled));
            _opening.Remove(key);
            if (!_previewKeys.Contains(key))
                Log($"registering {key}:{account.Port.ToString(CultureInfo.InvariantCulture)} over {(account.Transport == Transport.Tcp ? "TCP" : "UDP")}");
            var early = _early.Where(e => AccountOf(e) == key).ToList();
            _early = _early.Where(e => AccountOf(e) != key).ToList();
            foreach (var e in early) session.Receive(e);
        }
        catch (Exception error)
        {
            _opening.Remove(key);
            FallbackStatus.Registration = new RegistrationState.Failed("could not start the phone");
            Log($"could not start the phone of {key}: {ErrorName(error)}", LogKind.Error);
            Show("toastCouldNotStartPhone", "exclamationmark.triangle.fill");
            RetireAccountsIfUnused();
        }
    }

    private Task EnsureAccounts()
    {
        if (_accountsMade is null)
        {
            var synthetic = UseSyntheticSource;
            var made = MakeAccounts(synthetic);
            // TS clears accountsMade in a .catch that runs a microtask after this assignment. Here a phone that refuses at once
            // has already run that catch, so the assignment must not bring the failed task back.
            _accountsMade = made.IsFaulted ? null : made;
            return made;
        }
        return _accountsMade;
    }

    private async Task MakeAccounts(bool synthetic)
    {
        try
        {
            await Phone.CreateAccounts(new AccountsOptions(synthetic ? MediaMode.Synthetic : MediaMode.Automatic));
        }
        catch
        {
            _accountsMade = null;
            throw;
        }
        _phoneIsSynthetic = synthetic;
    }

    /// <summary>What the registration policy decides on: the switches, and which accounts have a call.</summary>
    private SwitchState SwitchState => new(
        IsEphemeralCLISession,
        new HashSet<string>(AccountStore.SwitchedOn.Select(p => p.Id).Concat(_sessions.Where(s => s.ProfileId is not null).Select(s => s.ProfileId!))),
        new HashSet<string>(_sessions.Where(s => s.HasCall && s.ProfileId is not null).Select(s => s.ProfileId!)));

    // MARK: Events

    private void Route(PhoneEvent e)
    {
        var account = AccountOf(e);
        var session = _sessions.Find(s => s.Key == account);
        if (session is not null) session.Receive(e);
        else if (_opening.Contains(account)) _early.Add(e);
    }

    private void Handle(KitEvent e, AccountSession session)
    {
        if (!_previewKeys.Contains(session.Key)) Log($"{session.Account.User}: {PhoneStatusLog.LogLine(e)}", CallHistoryLog.LogKind(e));
        MergeRecords(session);
        switch (e)
        {
            case KitEvent.Registered:
                AutoCallOnRegistered(session);
                break;
            case KitEvent.Incoming:
                if (Options.AutoAnswer) _ = Answer(session.Key, true);
                break;
            case KitEvent.Answered:
                LastReport = null;
                break;
            case KitEvent.HoldFailed holdFailed:
                Show("toastRemoteHoldRefused", "exclamationmark.triangle.fill", [holdFailed.Status.ToString(CultureInfo.InvariantCulture)]);
                break;
            case KitEvent.Stopped:
                Close(session);
                break;
            case KitEvent.Ended ended:
                LastReport = ended.Report;
                break;
            case KitEvent.Cancelled:
                Show("toastMissedCall", "phone.arrow.down.left");
                break;
        }
    }

    public void Show(string key, string symbol, IReadOnlyList<string>? args = null)
    {
        _nextToastId += 1;
        var id = _nextToastId;
        Toast = new Toast(id, symbol, key, args ?? []);
        if (_toastTimer is not null) Clock.ClearTimeout(_toastTimer);
        _toastTimer = Clock.SetTimeout(() =>
        {
            if (Toast?.Id != id) return;
            Toast = null;
            Notify();
        }, 4000);
        Notify();
    }

    private void MergeRecords(AccountSession session)
    {
        var news = session.History.Records.Where(r => r.Id > session.MergedThrough).ToList();
        if (news.Count == 0) return;
        AllCalls.Merge(news);
        session.MergedThrough = news.Max(r => r.Id);
    }

    /// <summary>Puts each account's call on the board and tells what changed.</summary>
    private void RefreshBoard()
    {
        foreach (var row in Board.Rows.ToList())
        {
            if (!_sessions.Any(s => s.Key == row.Id)) Board.Set(null, row.Id);
        }
        foreach (var session in _sessions) Board.Set(session.Row, session.Key);
        SyncMedia();
        Notify();
    }

    // MARK: What the stage shows (TS 873-892)

    /// <summary>The first ringing call.</summary>
    public string? RingingKey => Board.Rows.FirstOrDefault(r => r.Phase == CallPhase.Incoming)?.Id;

    /// <summary>The calls the stage shows a tile of, in board order: every active call, once two or more have video.</summary>
    public IReadOnlyList<CallRow> TileRows
    {
        get
        {
            var active = Board.Rows.Where(r => r.Phase == CallPhase.Active).ToList();
            return active.Count(r => r.Video) >= 2 ? active : [];
        }
    }

    public bool IsCallActive => Board.Focus?.Phase == CallPhase.Active;

    public bool IsHeld
    {
        get
        {
            if (Board.Focus?.Mode == CallMode.Held) return true;
            return Status.Call is CallState.Active { Held: true };
        }
    }

    // MARK: What the views read

    private AccountSession? Session(string key) => _sessions.Find(s => s.Key == key);

    /// <summary>The first account of this user name (Swift session(user:), which the launch script names accounts by).</summary>
    public AccountSession? SessionOfUser(string user) => _sessions.Find(s => s.Account.User == user);

    /// <summary>The switched-on accounts in the order of the account list (the order they came up in varies).</summary>
    public IReadOnlyList<AccountSession> ListedSessions
    {
        get
        {
            var profiles = AccountStore.Profiles.ToList();
            int Rank(AccountSession s)
            {
                var i = profiles.FindIndex(p => p.Id == s.ProfileId);
                return i < 0 ? int.MaxValue : i;
            }
            // OrderBy is a stable sort, as Array.prototype.sort is.
            return _sessions.Where(s => !_previewKeys.Contains(s.Key)).OrderBy(Rank).ToList();
        }
    }

    /// <summary>The account the dialer calls from: the chosen one's, else the first switched-on one, else the first.</summary>
    public AccountSession? DialSession
    {
        get
        {
            var first = AccountStore.SwitchedOn.FirstOrDefault(p => _sessions.Any(s => s.ProfileId == p.Id));
            var preferred = DialFromKey ?? (first is not null ? KeyOf(first) : null);
            return _sessions.Find(s => preferred is not null && s.Key == preferred) ?? _sessions.FirstOrDefault();
        }
    }

    /// <summary>The account the dialer calls from, by key; null: the first switched-on one.</summary>
    public string? DialFromKey { get; set; }

    /// <summary>The account of the call the stage shows.</summary>
    public AccountSession? FocusSession
    {
        get
        {
            var focus = Board.Focus;
            // A preview call has no phone of its own to the stage (Swift has none behind it): no status, clock or stats.
            return focus is not null && !_previewKeys.Contains(focus.Id) ? Session(focus.Id) : null;
        }
    }

    /// <summary>The stage's status: the focus call's account, else the dialer's.</summary>
    public PhoneStatus Status => (FocusSession ?? DialSession)?.Status ?? FallbackStatus;

    public bool IsRegistered => _sessions.Any(s => s.IsRegistered);

    public bool IsRegistering =>
        !IsRegistered && (_opening.Count > 0 || _sessions.Any(s => s.Status.Registration is RegistrationState.Registering));

    public bool CanRegister
    {
        get
        {
            var port = PortTextPattern().IsMatch(PortText)
                ? double.Parse(PortText, NumberStyles.AllowLeadingSign, CultureInfo.InvariantCulture)
                : 0;
            return User != "" && Server != "" && port >= 1 && port <= 65535 && !IsLoadingPassword;
        }
    }

    /// <summary>The media source is the accounts': it is changed before they are made.</summary>
    public bool CanChangeSource => _accountsMade is null && _sessions.Count == 0 && _opening.Count == 0;

    public bool IsCallIdle => Board.Rows.Count == 0;

    /// <summary>user@domain of an account or profile.</summary>
    public static string KeyOf(Account account) => KeyOf(account.User, account.Domain);

    public static string KeyOf(AccountProfile profile) => KeyOf(profile.User, profile.Domain);

    public static string KeyOf(string user, string domain) => $"{user}@{domain}";

    /// <summary>What Swift's \(error) prints for a PhoneError: the case name.</summary>
    private static string ErrorName(Exception error) => error is PhoneException phone ? phone.Error.TsName() : Describe(error);

    /// <summary>TS describe: the message of an Error (AccountValidationFailure's included); every C# exception has one.</summary>
    private static string Describe(Exception error) => error.Message;

    /// <summary>TS promise.catch(() =&gt; undefined).</summary>
    private static async Task Quietly(Task task)
    {
        try
        {
            await task;
        }
        catch
        {
            // ignored, as the TS .catch(() => undefined)
        }
    }

    /// <summary>The kit's PhoneAccount as the phone's Account (TS has one Account type).</summary>
    private static Account ToAccount(PhoneAccount a) => new(a.User, a.Password, a.Domain, a.Port, a.Transport, a.OutboundProxy);

    private static string AccountOf(PhoneEvent e) => e switch
    {
        PhoneEvent.RegistrationEvent r => r.Account,
        PhoneEvent.IncomingEvent i => i.Account,
        PhoneEvent.CallEvent c => c.Account,
        PhoneEvent.ModeEvent m => m.Account,
        _ => throw new InvalidOperationException("unknown phone event " + e),
    };
}
