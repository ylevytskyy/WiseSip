using Demo.Core.Kit;
using Demo.Core.View;
using Xunit;

namespace Demo.Core.Tests.View;

// New tests: view/state.ts has no test file of its own in the Expo sample.
public class StateTests
{
    private static CallRowView Row(string id, CallPhase phase) =>
        new(id, "1171@x", "1003", Direction.Outgoing, phase, CallMode.Idle, false, false, null, null, []);

    private static CallView CallOf(CallState status, IReadOnlyList<CallRowView> rows, string? focusId) =>
        new(status, null, null, rows, focusId, false, [], false, true, false, false, 0, null);

    // describe: isCallIdle and isCallActive
    [Fact(DisplayName = "a call view with no rows is idle and not active")]
    public void ACallViewWithNoRowsIsIdleAndNotActive()
    {
        var call = CallOf(new CallState.Idle(), [], null);
        Assert.True(ViewStates.IsCallIdle(call));
        Assert.False(ViewStates.IsCallActive(call));
    }

    [Fact(DisplayName = "a focused active row is active even when the status says idle (the preview calls)")]
    public void AFocusedActiveRowIsActiveEvenWhenTheStatusSaysIdle()
    {
        var call = CallOf(new CallState.Idle(), [Row("a", CallPhase.Active)], "a");
        Assert.True(ViewStates.IsCallActive(call));
        Assert.False(ViewStates.IsCallIdle(call));
    }

    [Fact(DisplayName = "a ringing focus row or an active row that is not the focus is not active")]
    public void ARingingFocusRowOrAnActiveRowThatIsNotTheFocusIsNotActive()
    {
        Assert.False(ViewStates.IsCallActive(CallOf(new CallState.Idle(), [Row("a", CallPhase.RingingOut)], "a")));
        Assert.False(ViewStates.IsCallActive(CallOf(new CallState.Idle(), [Row("a", CallPhase.Active), Row("b", CallPhase.Dialing)], "b")));
    }

    // describe: noActions
    [Fact(DisplayName = "NoActions.SaveProfile fails with a storage error, delete completes and the password is empty")]
    public async Task NoActionsSaveProfileFailsWithAStorageError()
    {
        IActions actions = new NoActions();
        var result = await actions.SaveProfile(new AccountDraft());
        Assert.Equal(new SaveResult.Failure(new AccountSaveError.Storage()), result);
        await actions.DeleteProfile("x");
        Assert.Equal("", await actions.LoadPassword("x"));
        actions.Call(true);
        actions.HangUp();
    }
}
