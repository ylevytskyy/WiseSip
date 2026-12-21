using Demo.Core.Kit;
using Demo.Core.Tests.Support;
using Xunit;

namespace Demo.Core.Tests.Kit;

public class CallBoardTests
{
    private static CallRow Row(string key, CallPhase phase = CallPhase.Active, CallMode mode = CallMode.Private) =>
        new(key, key, "1173", Direction.Outgoing, phase, mode, false, false, null);

    // describe: CallBoard
    [Fact(DisplayName = "rowsKeepFirstSeenOrderAndNilRemoves")]
    public void RowsKeepFirstSeenOrderAndNilRemoves()
    {
        var board = new CallBoard();
        board.Set(Row("a@x"), "a@x");
        board.Set(Row("b@x"), "b@x");
        board.Set(Row("a@x", CallPhase.Active, CallMode.Held), "a@x");
        Assert.Equal(new[] { "a@x", "b@x" }, board.Rows.Select(r => r.Id));
        Assert.Equal(CallMode.Held, board.Rows[0].Mode);
        board.Set(null, "a@x");
        Assert.Equal(new[] { "b@x" }, board.Rows.Select(r => r.Id));
        board.Set(null, "zzz");
        Assert.Single(board.Rows);
    }

    public static TheoryData<CallPhase, CallMode, CallAction[]> ActionCases => new()
    {
        { CallPhase.Incoming, CallMode.Idle, new[] { CallAction.Answer, CallAction.Decline } },
        { CallPhase.Dialing, CallMode.Idle, new[] { CallAction.HangUp } },
        { CallPhase.RingingOut, CallMode.Idle, new[] { CallAction.HangUp } },
        { CallPhase.Active, CallMode.Private, new[] { CallAction.Hold, CallAction.HangUp } },
        { CallPhase.Active, CallMode.Held, new[] { CallAction.Resume, CallAction.HangUp } },
        { CallPhase.Active, CallMode.Merged, new[] { CallAction.Split, CallAction.HangUp } },
        { CallPhase.Active, CallMode.Idle, new[] { CallAction.HangUp } },
    };

    [Theory(DisplayName = "actionTable")]
    [MemberData(nameof(ActionCases))]
    public void ActionTable(CallPhase phase, CallMode mode, CallAction[] expected)
    {
        var board = new CallBoard();
        board.Set(Row("a@x", phase, mode), "a@x");
        Assert.Equal(Dump.Of(expected), Dump.Of(board.Actions("a@x")));
    }

    [Fact(DisplayName = "actionTable: unknown key has no actions")]
    public void ActionTableUnknownKey()
    {
        Assert.Empty(new CallBoard().Actions("none"));
    }

    [Fact(DisplayName = "mergeAndFocusRules")]
    public void MergeAndFocusRules()
    {
        var board = new CallBoard();
        Assert.True(!board.CanMerge && board.Focus is null);
        board.Set(Row("a@x"), "a@x");
        Assert.False(board.CanMerge);
        Assert.Empty(board.Mergeable);
        board.Set(Row("b@x", CallPhase.Active, CallMode.Held), "b@x");
        Assert.True(board.CanMerge);
        Assert.Equal(new[] { "a@x", "b@x" }, board.Mergeable);
        Assert.Equal("a@x", board.Focus?.Id); // the private row
        board.Set(Row("a@x", CallPhase.Active, CallMode.Held), "a@x");
        Assert.Equal("a@x", board.Focus?.Id); // none private: the first
        board.Set(Row("a@x", CallPhase.Active, CallMode.Merged), "a@x");
        board.Set(Row("b@x", CallPhase.Active, CallMode.Merged), "b@x");
        Assert.False(board.CanMerge);
        Assert.Equal("a@x", board.Focus?.Id); // first merged
        board.Set(Row("c@x", CallPhase.Active, CallMode.Private), "c@x");
        Assert.Equal("c@x", board.Focus?.Id);
        board.Set(Row("b@x", CallPhase.Incoming, CallMode.Idle), "b@x");
        board.Set(null, "c@x");
        Assert.Empty(board.Mergeable); // one active row only
    }
}
