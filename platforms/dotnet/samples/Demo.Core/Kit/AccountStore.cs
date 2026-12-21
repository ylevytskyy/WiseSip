using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using static Demo.Core.Kit.AccountProfiles;

namespace Demo.Core.Kit;

/// <summary>AsyncStorage-like key-value storage; Swift's UserDefaults. Values are strings: a bool is "true"/"false".</summary>
public interface IKeyValueStorage
{
    Task<string?> GetItem(string key);

    Task SetItem(string key, string value);

    Task RemoveItem(string key);
}

/// <summary>Memory implementation, for tests and the web without storage.</summary>
public class MemoryStorage : IKeyValueStorage
{
    // Insertion order like a JS Map; setting an existing key keeps its place.
    private readonly OrderedDictionary<string, string> _map = new();

    public virtual Task<string?> GetItem(string key) => Task.FromResult(_map.TryGetValue(key, out var v) ? v : null);

    public virtual Task SetItem(string key, string value)
    {
        _map[key] = value;
        return Task.CompletedTask;
    }

    public virtual Task RemoveItem(string key)
    {
        _map.Remove(key);
        return Task.CompletedTask;
    }

    public IReadOnlyList<(string Key, string Value)> Entries() => _map.Select(e => (e.Key, e.Value)).ToList();
}

/// <summary>Why AccountStore.Save refused a draft that is valid by itself.</summary>
public sealed class AccountStoreError : Exception
{
    /// <summary>"duplicateAccount": another saved profile already has this user@domain.</summary>
    public AccountStoreError(string kind)
        : base(kind) => Kind = kind;

    public string Kind { get; }
}

/// <summary>
/// Owns saved AccountProfile persistence, the register switches, validation, and secret delegation. Passwords go
/// only to the ISecretStore, never to the storage. Swift's initialiser is AccountStore.Open here, since both
/// stores are asynchronous.
/// </summary>
public sealed partial class AccountStore
{
    private const string KeyProfiles = "accountProfiles";

    /// <summary>Written by versions that had one selected profile; read once by the register-switch migration.</summary>
    private const string KeyLegacySelectedId = "selectedAccountProfileID";

    private const string KeyDidMigrateLegacy = "didMigrateLegacyAccount";
    private const string KeyDidMigrateRegisterSwitch = "didMigrateRegisterSwitch";
    private const string KeyLegacyUser = "user";
    private const string KeyLegacyServer = "server";
    private const string KeyLegacyPort = "port";
    private const string KeyLegacyTcp = "tcp";

    // JSON.stringify does not escape non-ASCII or "+"; the relaxed encoder matches it.
    private static readonly JsonSerializerOptions JsonOptions = new() { Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping };

    [GeneratedRegex(@"^[+-]?[0-9]+\z")]
    private static partial Regex LegacyPortPattern();

    private IReadOnlyList<AccountProfile> _list = [];
    private readonly List<Action> _listeners = [];

    /// <summary>The tail of the queue every mutation runs through, so a check and its write never interleave with another mutation.</summary>
    private Task _queue = Task.CompletedTask;

    /// <summary>Null for an ephemeral store: nothing is loaded, migrated, or persisted.</summary>
    private readonly IKeyValueStorage? _storage;

    private readonly ISecretStore _secrets;

    private AccountStore(IKeyValueStorage? storage, ISecretStore secrets)
    {
        _storage = storage;
        _secrets = secrets;
    }

    public static async Task<AccountStore> Open(IKeyValueStorage? storage, ISecretStore secrets)
    {
        var store = new AccountStore(storage, secrets);
        if (storage is not null)
        {
            await store.LoadPersisted();
            await store.MigrateLegacyIfNeeded();
            await store.MigrateRegisterSwitchIfNeeded();
        }
        return store;
    }

    /// <summary>An account store for an ephemeral session: in memory only, no storage and no keychain.</summary>
    public static AccountStore Ephemeral() => new(null, new InMemorySecretStore());

    public IReadOnlyList<AccountProfile> Profiles => _list;

    /// <summary>Calls <paramref name="listener"/> after each change; returns the unsubscribe.</summary>
    public Action Subscribe(Action listener)
    {
        if (!_listeners.Contains(listener)) _listeners.Add(listener);
        return () => _listeners.Remove(listener);
    }

    /// <summary>Profiles whose register switch is on, in list order.</summary>
    public IReadOnlyList<AccountProfile> SwitchedOn => _list.Where(p => p.Register).ToList();

    public bool IsSwitchedOn(string id) => _list.Any(p => p.Id == id && p.Register);

    /// <summary>Runs <paramref name="work"/> after every earlier mutation has finished (success or failure); its result or error is its own.</summary>
    private Task<T> Serialised<T>(Func<Task<T>> work)
    {
        var run = RunAfter(_queue, work);
        _queue = Swallow(run);
        return run;
    }

    private static async Task<T> RunAfter<T>(Task previous, Func<Task<T>> work)
    {
        try
        {
            await previous;
        }
        catch
        {
            // the earlier mutation's failure is its own
        }
        return await work();
    }

    private static async Task Swallow(Task t)
    {
        try
        {
            await t;
        }
        catch
        {
            // keeps the queue alive after a failed mutation
        }
    }

    private Task Serialised(Func<Task> work) =>
        Serialised(async () =>
        {
            await work();
            return 0;
        });

    /// <summary>Turns a profile's register switch on or off and persists it; an unknown id does nothing.</summary>
    public Task SetRegister(bool on, string id) =>
        Serialised(async () =>
        {
            if (!_list.Any(p => p.Id == id)) return;
            _list = _list.Select(p => p.Id == id ? p with { Register = on } : p).ToList();
            await Persist();
        });

    /// <summary>
    /// True when an earlier profile has the same user@domain: such a profile (stored by an older build) is kept,
    /// but cannot be switched on, since its account is already the earlier one's.
    /// </summary>
    public bool IsDuplicateOfEarlier(string id)
    {
        var index = _list.ToList().FindIndex(p => p.Id == id);
        if (index < 0) return false;
        var profile = _list[index];
        return _list.Take(index).Any(p => p.User == profile.User && p.Domain == profile.Domain);
    }

    /// <summary>
    /// The profiles that register at launch: the ones switched on, else with autoRegister the first one, for this
    /// launch only (its stored switch does not change).
    /// </summary>
    public IReadOnlyList<AccountProfile> ProfilesToRegisterAtLaunch(bool autoRegister)
    {
        var on = SwitchedOn;
        if (on.Count > 0 || !autoRegister) return on;
        return _list.Count > 0 ? [_list[0]] : [];
    }

    public Task<AccountProfile> Save(AccountDraft draft) => Serialised(() => SaveNow(draft));

    private async Task<AccountProfile> SaveNow(AccountDraft draft)
    {
        var result = ValidateDraft(draft);
        if (result is ValidationResult.Failed failed) throw new AccountValidationFailure(failed.Errors);
        var (profile, password) = (ValidationResult.Ok)result;
        var existing = _list.FirstOrDefault(p => p.Id == profile.Id);
        var movesOntoAnother = existing is not null ? existing.User != profile.User || existing.Domain != profile.Domain : true;
        if (movesOntoAnother && _list.Any(p => p.Id != profile.Id && p.User == profile.User && p.Domain == profile.Domain))
            throw new AccountStoreError("duplicateAccount");
        // An empty password never overwrites a stored secret: the editor saves before its async password load
        // lands, and a failed keychain read must not wipe it.
        if (password != "") await _secrets.Save(password, profile.Id);
        var index = _list.ToList().FindIndex(p => p.Id == profile.Id);
        _list = index >= 0
            ? _list.Select((p, i) => i == index ? profile : p).ToList()
            : [.. _list, profile];
        await Persist();
        return profile;
    }

    public Task Delete(string id) =>
        Serialised(async () =>
        {
            if (!_list.Any(p => p.Id == id)) return;
            await _secrets.Delete(id);
            _list = _list.Where(p => p.Id != id).ToList();
            await Persist();
        });

    public Task<string?> Password(string id) => _secrets.Load(id);

    public Task MigrateLegacyIfNeeded() => Serialised(MigrateLegacyNow);

    private async Task MigrateLegacyNow()
    {
        var storage = _storage;
        if (storage is null) return;
        if (await storage.GetItem(KeyDidMigrateLegacy) == "true") return;
        try
        {
            if (_list.Count > 0) return;
            var rawUser = await storage.GetItem(KeyLegacyUser) ?? "";
            var user = JsTrim(rawUser);
            var server = JsTrim(await storage.GetItem(KeyLegacyServer) ?? "");
            if (user == "" || server == "") return;

            // Swift: an Int in 1...65535, else 5060.
            var rawPort = await storage.GetItem(KeyLegacyPort);
            var n = rawPort is not null && LegacyPortPattern().IsMatch(rawPort)
                ? double.Parse(rawPort, System.Globalization.NumberStyles.AllowLeadingSign, System.Globalization.CultureInfo.InvariantCulture)
                : double.NaN;
            var port = n >= 1 && n <= 65535 ? (int)n : 5060;
            var transport = await storage.GetItem(KeyLegacyTcp) == "true" ? Transport.Tcp : Transport.Udp;

            var profile = MakeProfile(user, server, label: "", port: port, transport: transport, outboundProxy: null, register: false);

            async Task<string?> Attempt(string account)
            {
                try
                {
                    return await _secrets.Load(account);
                }
                catch
                {
                    return null;
                }
            }

            var legacyPassword = await Attempt(rawUser) ?? (rawUser != user ? await Attempt(user) : null);
            if (legacyPassword is not null)
            {
                try
                {
                    await _secrets.Save(legacyPassword, profile.Id);
                }
                catch
                {
                    // best effort, as Swift's try?
                }
            }

            _list = [profile];
            await Persist();
        }
        finally
        {
            await storage.SetItem(KeyDidMigrateLegacy, "true");
        }
    }

    /// <summary>
    /// Before the switch only the selected profile (the stored one, else the first) registered at launch, and only
    /// with autoRegister: keep exactly that one on, once. The stored selection is dropped after it.
    /// </summary>
    private Task MigrateRegisterSwitchIfNeeded() => Serialised(MigrateRegisterSwitchNow);

    private async Task MigrateRegisterSwitchNow()
    {
        var storage = _storage;
        if (storage is null) return;
        if (await storage.GetItem(KeyDidMigrateRegisterSwitch) == "true") return;
        var stored = await storage.GetItem(KeyLegacySelectedId);
        var match = stored is not null ? _list.FirstOrDefault(p => p.Id.ToUpperInvariant() == stored.ToUpperInvariant()) : null;
        var selectedId = match?.Id ?? _list.FirstOrDefault()?.Id;
        _list = _list.Select(p => p with { Register = p.Id == selectedId && p.Register }).ToList();
        await storage.RemoveItem(KeyLegacySelectedId);
        await storage.SetItem(KeyDidMigrateRegisterSwitch, "true");
        await Persist();
    }

    private async Task LoadPersisted()
    {
        var text = _storage is null ? null : await _storage.GetItem(KeyProfiles);
        if (text is null) return;
        try
        {
            if (JsonNode.Parse(text) is JsonArray raw) _list = raw.Select(ProfileFromJson).ToList();
        }
        catch
        {
            // unreadable data: start empty, as Swift's try?
        }
    }

    private async Task Persist()
    {
        if (_storage is not null)
        {
            var array = new JsonArray(_list.Select(p => (JsonNode?)ProfileToJson(p)).ToArray());
            await _storage.SetItem(KeyProfiles, array.ToJsonString(JsonOptions));
        }
        foreach (var l in _listeners.ToList())
            if (_listeners.Contains(l)) l();
    }
}
