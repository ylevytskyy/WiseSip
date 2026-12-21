using Demo.Core.Tests.Support;
using Xunit;

namespace Demo.Core.Tests.Model;

// Port of platforms/expo/wise_sip_demo/src/model/__tests__/eventsLog.test.ts.
public class EventsLogTests
{
    // describe: the events log (Swift PhoneModel.clearLog)
    [Fact(DisplayName = "empties the log on Clear and tells the views")]
    public async Task EmptiesTheLogOnClearAndTellsTheViews()
    {
        var rig = await EditorRig.MakeEditorRig(new EditorRigOptions { Synthetic = false });
        Assert.True(rig.View().Log.Count > 0);
        var told = 0;
        rig.Model.Subscribe(() => told += 1);
        rig.Model.Actions.ClearLog();
        Assert.Empty(rig.View().Log);
        Assert.Equal(1, told);
    }
}
