using Demo.Core.Model;
using Demo.Core.Tests.Support;
using Xunit;

namespace Demo.Core.Tests.Model;

// Port of platforms/expo/wise_sip_demo/src/model/__tests__/usePhoneModel.test.ts (slice P4); the last two tests are new.
public class PhoneModelObserverTests
{
    // describe: usePhoneModel
    [Fact(DisplayName = "gives a component the view state of its model and the model actions")]
    public async Task GivesStateAndActions()
    {
        var rig = await Rig.MakeRig();
        await rig.Advance(300);
        using var observer = new PhoneModelObserver(rig.Model);
        Assert.True(observer.State.IsRegistered);
        Assert.Equal(Dump.Of(rig.View()), Dump.Of(observer.State));
        Assert.Same(rig.Model.Actions, observer.Actions);
    }

    // NEW: no TS counterpart (the hook re-renders its component; the observer raises PropertyChanged).
    [Fact(DisplayName = "raises PropertyChanged for State when the model changes, and stops after Dispose")]
    public async Task RaisesAndStops()
    {
        var rig = await Rig.MakeRig();
        var observer = new PhoneModelObserver(rig.Model);
        var raised = new List<string?>();
        observer.PropertyChanged += (_, e) => raised.Add(e.PropertyName);
        var before = observer.State;
        Assert.False(observer.State.IsRegistered);
        await rig.Advance(300);
        Assert.NotEmpty(raised);
        Assert.All(raised, name => Assert.Equal("State", name));
        Assert.True(observer.State.IsRegistered);
        Assert.NotSame(before, observer.State);
        observer.Dispose();
        raised.Clear();
        rig.Model.Actions.SetTarget("1003");
        Assert.Empty(raised);
    }

    // NEW: the state is only recomputed when the model's version moved.
    [Fact(DisplayName = "keeps the same state object while the model has not changed")]
    public async Task KeepsStateWhileUnchanged()
    {
        var rig = await Rig.MakeRig();
        using var observer = new PhoneModelObserver(rig.Model);
        Assert.Same(observer.State, observer.State);
    }
}
