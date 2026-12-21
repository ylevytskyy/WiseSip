using Demo.Core.Kit;
using Xunit;

namespace Demo.Core.Tests.Kit;

public class AccountPolicyTests
{
    private static SwitchState MakeState(bool ephemeral = false, string[]? on = null, string[]? withCall = null) =>
        new(ephemeral, new HashSet<string>(on ?? []), new HashSet<string>(withCall ?? []));

    private static AccountDecision Refuse(AccountRefusal reason) => new AccountDecision.Refuse(reason);

    private static AccountDecision Apply(PhoneFollowUp followUp) => new AccountDecision.Apply(followUp);

    // describe: RegistrationPolicy
    [Fact(DisplayName = "switchEphemeralRefusesEverything")]
    public void SwitchEphemeralRefusesEverything()
    {
        const string id = "ID-1";
        var s = MakeState(ephemeral: true, on: [id]);
        Assert.Equal(Refuse(AccountRefusal.EphemeralCLISession), RegistrationPolicy.Decide(new SwitchAction.SetRegister(id, true), s));
        Assert.Equal(Refuse(AccountRefusal.EphemeralCLISession), RegistrationPolicy.Decide(new SwitchAction.Save(id), s));
        Assert.Equal(Refuse(AccountRefusal.EphemeralCLISession), RegistrationPolicy.Decide(new SwitchAction.Delete(id), s));
        Assert.False(RegistrationPolicy.CanModify(id, s));
        Assert.False(RegistrationPolicy.CanModify(null, s));
    }

    [Fact(DisplayName = "switchTableTwoAccountsOnlyTheOneWithACallIsRefused")]
    public void SwitchTableTwoAccountsOnlyTheOneWithACallIsRefused()
    {
        const string busy = "BUSY", idle = "IDLE", off = "OFF";
        var s = MakeState(on: [busy, idle], withCall: [busy]);
        Assert.Equal(Refuse(AccountRefusal.CallInProgress), RegistrationPolicy.Decide(new SwitchAction.SetRegister(busy, false), s));
        Assert.Equal(Refuse(AccountRefusal.CallInProgress), RegistrationPolicy.Decide(new SwitchAction.Save(busy), s));
        Assert.Equal(Refuse(AccountRefusal.CallInProgress), RegistrationPolicy.Decide(new SwitchAction.Delete(busy), s));
        Assert.False(RegistrationPolicy.CanModify(busy, s));

        Assert.Equal(Apply(PhoneFollowUp.Unregister), RegistrationPolicy.Decide(new SwitchAction.SetRegister(idle, false), s));
        Assert.Equal(Apply(PhoneFollowUp.Reregister), RegistrationPolicy.Decide(new SwitchAction.Save(idle), s));
        Assert.Equal(Apply(PhoneFollowUp.Unregister), RegistrationPolicy.Decide(new SwitchAction.Delete(idle), s));
        Assert.True(RegistrationPolicy.CanModify(idle, s));

        Assert.Equal(Apply(PhoneFollowUp.Reregister), RegistrationPolicy.Decide(new SwitchAction.SetRegister(off, true), s));
        Assert.Equal(Apply(PhoneFollowUp.None), RegistrationPolicy.Decide(new SwitchAction.Save(off), s));
        Assert.Equal(Apply(PhoneFollowUp.None), RegistrationPolicy.Decide(new SwitchAction.Save(null), s));
        Assert.Equal(Apply(PhoneFollowUp.None), RegistrationPolicy.Decide(new SwitchAction.Delete(off), s));
        Assert.True(RegistrationPolicy.CanModify(null, s));
    }
}
