using Demo.Core.Model;
using Xunit;

namespace Demo.Core.Tests.Model;

// Port of platforms/expo/wise_sip_demo/src/model/__tests__/unregisterAll.test.ts (slice P4).
public class UnregisterAllTests
{
    // describe: Unregister in the account menu (Swift PhoneModel.unregister)
    [Fact(DisplayName = "takes every account offline")]
    public async Task TakesEveryAccountOffline()
    {
        var app = await Web.StartWebApp("?accounts=1001:test1001,1002:test1002&clock=2026-01-01T07:05:13&script=wait=3");
        await app.ScriptDone;
        Assert.Equal(2, ViewStateMapper.ToViewState(app.Model).Accounts.Count);
        var told = 0;
        app.Model.Subscribe(() => told += 1);
        app.Model.Actions.Unregister();
        Assert.True(told > 0);
        Assert.Empty(ViewStateMapper.ToViewState(app.Model).Accounts);
        Assert.False(ViewStateMapper.ToViewState(app.Model).IsRegistered);
    }
}
