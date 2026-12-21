using WiseSip.Internal;
using WiseSip.Tests;
using Xunit;

namespace WiseSip.Windows.Tests;

public sealed class CallViewModelTests
{
    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(10);

    private static async Task Eventually(Func<bool> condition, string what)
    {
        var clock = System.Diagnostics.Stopwatch.StartNew();
        while (!condition())
        {
            if (clock.Elapsed > Patience) throw new Xunit.Sdk.XunitException($"timed out after {Patience.TotalSeconds:0} s waiting for: {what}");
            await Task.Delay(5);
        }
    }

    // A call of the fake Core, brought to the snapshot the test names, with its phone.
    private static async Task<(Phone Phone, FakeCore Core, Call Call)> Setup(CallSnapshot first, CallSnapshot? then = null)
    {
        var core = new FakeCore();
        var phone = new Phone(core, MediaOptions.Custom);
        core.SendCall(CoreChange.Created, first);
        await Eventually(() => phone.Calls.Count == 1, "the call is listed");
        Call call = phone.Calls[0];
        if (then is { } next)
        {
            core.SendCall(CoreChange.Answered, next);
            await Eventually(() => call.State == next.State && call.IsOnHold == next.Held && call.IsRemoteOnHold == next.RemoteHeld, "the call has the new state");
        }
        return (phone, core, call);
    }

    private static readonly string[] All = { "Mute", "Stop video", "Hold", "Keypad", "End" };

    // The snapshot a case name stands for (the snapshot type is internal, so a theory cannot carry it).
    private static CallSnapshot Snapshot(string name)
    {
        CallSnapshot active = FakeCore.Answered(FakeCore.Outgoing(1));
        return name switch
        {
            "calling" => FakeCore.Outgoing(1),
            "active" => active,
            "audio" => FakeCore.Answered(FakeCore.Outgoing(1), video: false),
            "held" => active with { Held = true },
            "remote-held" => active with { RemoteHeld = true },
            "declined" => FakeCore.Ended(active, CallEndKind.Declined),
            _ => throw new ArgumentException(name),
        };
    }

    public static IEnumerable<object[]> States()
    {
        yield return new object[] { "calling", "Calling…", All };
        yield return new object[] { "active", "00:00", All };
        yield return new object[] { "audio", "00:00", new[] { "Mute", "Hold", "Keypad", "End" } };
        yield return new object[] { "held", "On hold", new[] { "Mute", "Stop video", "Resume", "Keypad", "End" } };
        yield return new object[] { "remote-held", "Held by the other side", All };
        yield return new object[] { "declined", "Declined", Array.Empty<string>() };
    }

    [Theory]
    [MemberData(nameof(States))]
    public async Task StateText_and_Buttons_are_those_of_the_SwiftUI_view(string state, string text, string[] buttons)
    {
        var (phone, _, call) = await Setup(FakeCore.Outgoing(1), Snapshot(state));
        await using var _ = phone;
        using var model = new CallViewModel(call, phone, new FixedTime());

        Assert.Equal(text, model.StateText);
        Assert.Equal(buttons, model.Buttons.Select(b => b.Title).ToArray());
    }

    [Fact]
    public async Task Commands_reach_the_core_and_a_refused_one_sets_the_error_line()
    {
        CallSnapshot active = FakeCore.Answered(FakeCore.Outgoing(1));
        var (phone, core, call) = await Setup(FakeCore.Outgoing(1), active);
        await using var _ = phone;
        using var model = new CallViewModel(call, phone, new FixedTime());
        Action<CallControl> press = control => model.Buttons.Single(b => b.Control == control).Command.Execute(null);

        press(CallControl.Mute);
        press(CallControl.Camera);
        press(CallControl.Hold);
        core.SendCall(CoreChange.Held, active with { Held = true });
        await Eventually(() => call.IsOnHold, "held");
        press(CallControl.Hold); // now Resume
        model.SendDigitCommand.Execute("5");
        press(CallControl.End);

        Assert.Equal(new[] { "mute:True", "camera:False", "hold:1", "resume:1", "dtmf:1:5", "hang_up:1" }, core.Commands.Skip(1).ToArray()); // the first is inputs
        Assert.Null(model.ErrorText);

        core.Refuse("hang_up", PhoneError.WrongState);
        press(CallControl.End);
        Assert.Equal("Not possible in this state of the call.", model.ErrorText);
        press(CallControl.Hold); // a command that is accepted clears the line
        Assert.Null(model.ErrorText);
    }

    [Fact]
    public async Task CloseKeypad_hides_an_open_keypad_and_is_safe_after_the_call_has_ended()
    {
        CallSnapshot active = FakeCore.Answered(FakeCore.Outgoing(1));
        var (phone, core, call) = await Setup(FakeCore.Outgoing(1), active);
        await using var _ = phone;
        using var model = new CallViewModel(call, phone, new FixedTime());
        model.Buttons.Single(b => b.Control == CallControl.Keypad).Command.Execute(null);
        Assert.True(model.ShowsKeypad);
        model.CloseKeypad();
        Assert.False(model.ShowsKeypad);

        model.Buttons.Single(b => b.Control == CallControl.Keypad).Command.Execute(null);
        core.SendCall(CoreChange.Ended, FakeCore.Ended(active, CallEndKind.RemoteHangup));
        await Eventually(() => model.IsEnded, "the call has ended");
        Assert.Empty(model.Buttons);
        Assert.False(model.ShowsKeypad); // an ended call shows no keypad
        model.CloseKeypad(); // the flyout's Closed handler: it must not throw
        Assert.False(model.ShowsKeypad);
    }

    private sealed class FixedTime : TimeProvider
    {
        public override DateTimeOffset GetUtcNow() => new(2026, 11, 22, 12, 0, 0, TimeSpan.Zero);
    }
}
