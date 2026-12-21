using System.Globalization;
using Demo.Core.Kit;
using Demo.Core.Phone;
using Demo.Core.View;

namespace Demo.Core.Model;

// TS model/phoneModel.ts 349-614: the register switches, the account editor, the sign-in form, unregister and shutdown.
public sealed partial class PhoneModel
{
    public bool CanModifyProfile(string? id) => RegistrationPolicy.CanModify(id, SwitchState);

    /// <summary>
    /// Turns the register switch of a profile on (it registers) or off (it unregisters); an account with a call is not switched
    /// off, and the refusal is told.
    /// </summary>
    public async Task SetRegister(bool on, string id)
    {
        var profile = AccountStore.Profiles.FirstOrDefault(p => p.Id == id);
        if (profile is null) return;
        var decision = RegistrationPolicy.Decide(new SwitchAction.SetRegister(id, on), SwitchState);
        if (decision is AccountDecision.Refuse refuse)
        {
            if (refuse.Reason == AccountRefusal.CallInProgress) Show("accountEditorRegisterBusy", "phone.fill");
            return;
        }
        if (on && AccountStore.IsDuplicateOfEarlier(id))
        {
            Show("accountDuplicateRefused", "exclamationmark.triangle.fill");
            return;
        }
        await AccountStore.SetRegister(on, id);
        if (on) SwitchOn(profile);
        else SwitchOff(id);
        Notify();
    }

    /// <summary>What the account of a profile is doing with its registration now.</summary>
    public RegistrationState Registration(string id)
    {
        var session = _sessions.Find(s => s.ProfileId == id);
        if (session is not null) return session.Status.Registration;
        var profile = AccountStore.Profiles.FirstOrDefault(p => p.Id == id);
        return profile is not null && _opening.Contains(KeyOf(profile)) ? new RegistrationState.Registering() : new RegistrationState.Idle();
    }

    private void SwitchOff(string profileId)
    {
        var profile = AccountStore.Profiles.FirstOrDefault(p => p.Id == profileId);
        if (profile is not null) _opening.Remove(KeyOf(profile));
        foreach (var session in _sessions.ToList())
        {
            if (session.ProfileId == profileId) Close(session);
        }
        RetireAccountsIfUnused();
    }

    // MARK: Profiles (the account editor)

    /// <summary>The saved profile whose user and server the sign-in form shows now.</summary>
    private AccountProfile? ProfileInForm
    {
        get
        {
            var user = AccountProfiles.JsTrim(User);
            var domain = AccountProfiles.JsTrim(Server);
            return AccountStore.Profiles.FirstOrDefault(p => p.User == user && p.Domain == domain);
        }
    }

    private void ApplyProfileFields(AccountProfile profile, string password)
    {
        User = profile.User;
        Password = password;
        Server = profile.Domain;
        PortText = profile.Port.ToString(CultureInfo.InvariantCulture);
        Tcp = profile.Transport == Transport.Tcp;
        OutboundProxy = profile.OutboundProxy ?? "";
    }

    private void ClearAccountFields()
    {
        User = "";
        Password = "";
        Server = "";
        PortText = "5060";
        Tcp = false;
        OutboundProxy = "";
    }

    /// <summary>Fills the sign-in form from a saved profile (its password follows from the secret store).</summary>
    public void FillForm(string id)
    {
        var profile = AccountStore.Profiles.FirstOrDefault(p => p.Id == id);
        if (IsEphemeralCLISession || profile is null) return;
        ApplyProfileFields(profile, "");
        LoadSavedPassword(profile);
    }

    /// <summary>
    /// Reads a profile's saved password into the form. A read that a newer read superseded lands silently, and the password goes in
    /// only while the form still shows this profile.
    /// </summary>
    private void LoadSavedPassword(AccountProfile profile)
    {
        _passwordLoadGeneration += 1;
        var generation = _passwordLoadGeneration;
        IsLoadingPassword = true;
        Notify();
        _ = ReadSavedPassword(profile, generation);
    }

    /// <summary>The body of loadSavedPassword's fire-and-forget async block (TS 442-461).</summary>
    private async Task ReadSavedPassword(AccountProfile profile, int generation)
    {
        string? saved = null;
        Exception? failure = null;
        try
        {
            saved = await AccountStore.Password(profile.Id);
        }
        catch (Exception error)
        {
            failure = error;
        }
        if (_passwordLoadGeneration != generation) return;
        IsLoadingPassword = false;
        if (failure is not null) Log($"keychain read failed: {Describe(failure)}", LogKind.Warning);
        else
        {
            var current = AccountStore.Profiles.FirstOrDefault(p => p.Id == profile.Id);
            if (current is not null && User == current.User && Server == current.Domain) Password = saved ?? "";
        }
        Notify();
    }

    /// <summary>A profile's saved password; empty when there is none or it cannot be read.</summary>
    public async Task<string> LoadPassword(string id)
    {
        try
        {
            return await AccountStore.Password(id) ?? "";
        }
        catch
        {
            return "";
        }
    }

    /// <summary>Saves a draft of the editor; a switched-on profile registers again with what was saved.</summary>
    public async Task<SaveResult> SaveProfile(AccountDraft draft)
    {
        var decision = RegistrationPolicy.Decide(new SwitchAction.Save(draft.Id), SwitchState);
        if (decision is AccountDecision.Refuse refuse) return new SaveResult.Failure(new AccountSaveError.Refused(refuse.Reason));
        var followUp = ((AccountDecision.Apply)decision).FollowUp;
        var wasInForm = draft.Id is not null && AccountStore.Profiles.Any(p => p.Id == draft.Id && p.User == User && p.Domain == Server);
        try
        {
            var saved = await AccountStore.Save(draft);
            if (wasInForm) ApplyProfileFields(saved, draft.Id == saved.Id && draft.Password == "" ? Password : draft.Password);
            if (followUp == PhoneFollowUp.Reregister)
            {
                SwitchOff(saved.Id);
                if (saved.Register) SwitchOn(saved);
            }
            Notify();
            return new SaveResult.Ok(saved);
        }
        catch (AccountValidationFailure failure)
        {
            return new SaveResult.Failure(new AccountSaveError.Invalid(failure.Errors));
        }
        catch (AccountStoreError)
        {
            Show("accountDuplicateRefused", "exclamationmark.triangle.fill");
            return new SaveResult.Failure(new AccountSaveError.Refused(AccountRefusal.DuplicateAccount));
        }
        catch (Exception error)
        {
            Log($"account save failed: {Describe(error)}", LogKind.Warning);
            return new SaveResult.Failure(new AccountSaveError.Storage());
        }
    }

    /// <summary>Deletes a profile and its password; a switched-on one unregisters first. A profile with a call stays.</summary>
    public async Task DeleteProfile(string id)
    {
        var decision = RegistrationPolicy.Decide(new SwitchAction.Delete(id), SwitchState);
        if (decision is AccountDecision.Refuse) return;
        var profile = AccountStore.Profiles.FirstOrDefault(p => p.Id == id);
        if (((AccountDecision.Apply)decision).FollowUp == PhoneFollowUp.Unregister) SwitchOff(id);
        var wasInForm = profile is not null && profile.User == User && profile.Domain == Server;
        try
        {
            await AccountStore.Delete(id);
        }
        catch (Exception error)
        {
            Log($"account delete failed: {Describe(error)}", LogKind.Warning);
            return;
        }
        if (profile is not null && DialFromKey == KeyOf(profile)) DialFromKey = null;
        if (wasInForm)
        {
            var next = FormProfile;
            if (next is not null) FillForm(next.Id);
            else ClearAccountFields();
        }
        Notify();
    }

    /// <summary>Saves the sign-in form into the profile of its user and server (a new one if none), switched on; null when nothing is saved.</summary>
    private async Task<AccountProfile?> PersistSignInFormToStore()
    {
        // Saved profiles launched with --synthetic keep what they were.
        if (!IsEphemeralCLISession && Options.Synthetic) return null;
        var existing = ProfileInForm;
        try
        {
            return await AccountStore.Save(AccountProfiles.MakeDraft(
                id: existing?.Id,
                label: existing?.Label ?? "",
                user: User,
                password: Password,
                domain: Server,
                portText: PortText,
                transport: Tcp ? Transport.Tcp : Transport.Udp,
                outboundProxyText: OutboundProxy,
                register: true));
        }
        catch (Exception error)
        {
            Log($"account persist failed: {Describe(error)}", LogKind.Warning);
            return null;
        }
    }

    /// <summary>Registers the sign-in form's account, saved into its profile and switched on.</summary>
    public async Task Register()
    {
        if (!CanRegister) return;
        var proxy = AccountProfiles.JsTrim(OutboundProxy);
        // CanRegister has checked that PortText is digits with an optional plus sign, from 1 to 65535.
        var account = new Account(
            AccountProfiles.JsTrim(User), Password, AccountProfiles.JsTrim(Server),
            int.Parse(PortText, NumberStyles.AllowLeadingSign, CultureInfo.InvariantCulture),
            Tcp ? Transport.Tcp : Transport.Udp, proxy == "" ? null : proxy);
        var key = KeyOf(account);
        var running = _sessions.Find(s => s.Key == key);
        // An account that registers or is registered stays; one that failed starts again.
        if (running is not null)
        {
            if (running.Status.Registration is RegistrationState.Failed && !running.HasCall) Close(running);
            else return;
        }
        var saved = await PersistSignInFormToStore();
        _ = OpenNow(account, saved?.Id, saved is not null ? AccountProfiles.ProfileDisplayName(saved) : account.User);
    }

    /// <summary>Switches every account off; one with a call stays, and says so.</summary>
    public void Unregister()
    {
        // A profile still opening has no session to close: its switch goes off here.
        if (!IsEphemeralCLISession)
        {
            foreach (var profile in AccountStore.SwitchedOn)
            {
                if (_opening.Contains(KeyOf(profile)) && !_sessions.Any(s => s.ProfileId == profile.Id))
                    _ = AccountStore.SetRegister(false, profile.Id);
            }
        }
        _opening.Clear();
        foreach (var session in _sessions.ToList())
        {
            if (session.HasCall)
            {
                Show("accountEditorRegisterBusy", "phone.fill");
                continue;
            }
            if (session.ProfileId is { Length: > 0 } profileId && !IsEphemeralCLISession) _ = AccountStore.SetRegister(false, profileId);
            Close(session);
        }
        RetireAccountsIfUnused();
    }

    /// <summary>Stops following the account and takes its phone out of the Accounts; the last one out stops the Accounts.</summary>
    private void Close(AccountSession session)
    {
        if (!_sessions.Contains(session)) return;
        session.End();
        _sessions = _sessions.Where(s => s != session).ToList();
        MergeRecords(session);
        FallbackStatus = new PhoneStatus();
        Log($"unregistering {session.Key}");
        RefreshBoard();
        var key = session.Key;
        var removal = RemovePhone(key);
        // TS awaits phone.remove, so the delete there always follows this set. A removal that completed at once has already
        // deleted and retired; recording it now would leave it in the map for good.
        if (!removal.IsCompleted) _removals[key] = removal;
    }

    /// <summary>The body of close's async block (TS 569-573).</summary>
    private async Task RemovePhone(string key)
    {
        await Quietly(Phone.Remove(key));
        _removals.Remove(key);
        RetireAccountsIfUnused();
    }

    /// <summary>Ends the model for good: every account leaves, the Accounts stops, and nothing new starts. Safe to call again.</summary>
    public async Task Shutdown()
    {
        _shuttingDown = true;
        _opening.Clear();
        EndMedia();
        foreach (var session in _sessions.ToList()) Close(session);
        await Task.WhenAll(_removals.Values.ToList());
        if (_accountsStopping is not null) await _accountsStopping;
        if (_accountsMade is not null) await Quietly(_accountsMade);
        _accountsMade = null;
        PhoneError? error;
        try
        {
            error = await Phone.Stop();
        }
        catch
        {
            error = null;
        }
        if (error is { } stopError) Log($"the accounts did not stop cleanly: {stopError.TsName()}", LogKind.Warning);
    }

    /// <summary>Stops the Accounts when no account uses it or is about to.</summary>
    private void RetireAccountsIfUnused()
    {
        if (_accountsMade is null || _sessions.Count > 0 || _opening.Count > 0 || _removals.Count > 0) return;
        _accountsMade = null;
        _accountsStopping = StopAccounts(_accountsStopping);
    }

    /// <summary>The body of retireAccountsIfUnused's async block: after the previous stop, stops the Accounts (TS 599-603).</summary>
    private async Task StopAccounts(Task? previous)
    {
        if (previous is not null) await previous;
        var error = await Phone.Stop();
        if (error is { } stopError) Log($"the accounts did not stop cleanly: {stopError.TsName()}", LogKind.Warning);
    }
}
