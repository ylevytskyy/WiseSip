using Demo.Core.Kit;
using Demo.Core.Phone;

namespace Demo.Core.Model;

/// <summary>
/// The app over a real phone (port of startApp's native branch, phone/native.ts): the PhoneModel over any IWiseSipPhone, launched by the
/// parsed command line, else by the accounts saved in the store; it says DOTNET_CALL once per call and runs the launch script.
/// </summary>
public sealed class LiveApp : IRunningApp
{
    public required PhoneModel Model { get; init; }
    public required IClock Clock { get; init; }
    public required Task ScriptDone { get; init; }
    public required IWiseSipPhone Phone { get; init; }

    /// <param name="store">The saved accounts; ignored (the model makes an ephemeral store) when the launch gives accounts.</param>
    /// <param name="clock">Default: the system's, on the current synchronization context.</param>
    /// <param name="log">Where DOTNET_CALL goes (the caller's stdout).</param>
    public static async Task<LiveApp> Start(LaunchOptions launch, IWiseSipPhone phone, AccountStore? store = null, IClock? clock = null, Action<string>? log = null)
    {
        var effective = clock ?? new SystemClock(SynchronizationContext.Current);
        var model = await PhoneModel.Create(new PhoneModelOptions(phone, Launch: launch, Store: launch.IsEphemeral ? null : store, Clock: effective));
        if (log is not null) CallCountersLog.Attach(model, log);
        var sleep = effective is ManualClock manual ? ScriptRunner.VirtualSleep(manual) : Web.RealSleep(effective);
        var scriptDone = RunScript(model, launch, sleep);
        return new LiveApp { Model = model, Clock = effective, ScriptDone = scriptDone, Phone = phone };
    }

    private static async Task RunScript(PhoneModel model, LaunchOptions launch, Sleep sleep)
    {
        await sleep(0);
        await ScriptRunner.RunScript(model, launch.Script, sleep);
    }
}
