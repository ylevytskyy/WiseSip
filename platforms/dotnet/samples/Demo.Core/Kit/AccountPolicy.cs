namespace Demo.Core.Kit;

public enum AccountRefusal { EphemeralCLISession, CallInProgress, DuplicateAccount }

public enum PhoneFollowUp { None, Reregister, Unregister }

public abstract record AccountDecision
{
    public sealed record Refuse(AccountRefusal Reason) : AccountDecision;

    public sealed record Apply(PhoneFollowUp FollowUp) : AccountDecision;
}

/// <summary>The registration switches and the calls, seen by <see cref="RegistrationPolicy"/>. Ids are profile ids.</summary>
public sealed record SwitchState(bool IsEphemeralCLISession, IReadOnlySet<string> SwitchedOn, IReadOnlySet<string> WithCall);

public abstract record SwitchAction
{
    public sealed record SetRegister(string Id, bool On) : SwitchAction;

    /// <summary>A null id is a new profile.</summary>
    public sealed record Save(string? Id) : SwitchAction;

    public sealed record Delete(string Id) : SwitchAction;
}

public static class RegistrationPolicy
{
    private static AccountDecision Refuse(AccountRefusal reason) => new AccountDecision.Refuse(reason);

    private static AccountDecision Apply(PhoneFollowUp followUp) => new AccountDecision.Apply(followUp);

    /// <summary>Decides what a switch, save, or delete does to the accounts, per account: only an account with a call is protected.</summary>
    public static AccountDecision Decide(SwitchAction action, SwitchState state)
    {
        if (state.IsEphemeralCLISession) return Refuse(AccountRefusal.EphemeralCLISession);
        switch (action)
        {
            case SwitchAction.SetRegister a:
                if (a.On) return Apply(PhoneFollowUp.Reregister);
                return state.WithCall.Contains(a.Id) ? Refuse(AccountRefusal.CallInProgress) : Apply(PhoneFollowUp.Unregister);
            case SwitchAction.Save a:
                if (a.Id is null) return Apply(PhoneFollowUp.None);
                if (state.WithCall.Contains(a.Id)) return Refuse(AccountRefusal.CallInProgress);
                return Apply(state.SwitchedOn.Contains(a.Id) ? PhoneFollowUp.Reregister : PhoneFollowUp.None);
            case SwitchAction.Delete a:
                if (state.WithCall.Contains(a.Id)) return Refuse(AccountRefusal.CallInProgress);
                return Apply(state.SwitchedOn.Contains(a.Id) ? PhoneFollowUp.Unregister : PhoneFollowUp.None);
            default:
                throw new ArgumentOutOfRangeException(nameof(action));
        }
    }

    public static bool CanModify(string? profileId, SwitchState state)
    {
        if (state.IsEphemeralCLISession) return false;
        if (profileId is null) return true;
        return !state.WithCall.Contains(profileId);
    }
}
