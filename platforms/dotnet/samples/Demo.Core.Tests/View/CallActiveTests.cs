using Demo.Core.Kit;
using Demo.Core.Model;
using Demo.Core.View;
using Xunit;

namespace Demo.Core.Tests.View;

// Port of platforms/expo/wise_sip_demo/src/view/__tests__/callActive.test.ts (slice P5).
public class CallActiveTests
{
    private const string Clock = "&clock=2026-01-01T07:05:13";

    private static async Task<CallView> ViewOf(string search)
    {
        var app = await Web.StartWebApp(search);
        await app.ScriptDone;
        return ViewStateMapper.ToViewState(app.Model).Call;
    }

    // describe: what the stage reads of the call board (Swift isCallActive and isCallIdle)
    [Fact(DisplayName = "is idle with no row, and not active")]
    public async Task IdleWithNoRow()
    {
        var call = await ViewOf("?accounts=1001:test1001" + Clock + "&script=wait=3");
        Assert.Equal([true, false], [ViewStates.IsCallIdle(call), ViewStates.IsCallActive(call)]);
    }

    [Fact(DisplayName = "is active when the focus row is, also while the stage status of the dialer account is idle (the preview calls)")]
    public async Task ActiveForPreview()
    {
        var call = await ViewOf("?accounts=1001:test1001&preview=2" + Clock + "&script=wait=3");
        Assert.Equal(new CallState.Idle(), call.Status);
        Assert.Equal([false, true], [ViewStates.IsCallIdle(call), ViewStates.IsCallActive(call)]);
    }

    [Fact(DisplayName = "is not active while the call only dials")]
    public async Task NotActiveWhileDialing()
    {
        var call = await ViewOf("?accounts=1001:test1001" + Clock + "&script=wait=3,call=1003,wait=1");
        Assert.Equal([false, false], [ViewStates.IsCallIdle(call), ViewStates.IsCallActive(call)]);
    }
}
