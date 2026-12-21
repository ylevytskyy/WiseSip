using Demo.Core.Kit;
using Demo.Core.Phone;

namespace Demo.Core.Model;

/// <summary>What the window needs of a started app, simulated or live: its model, its clock and the end of its launch script.</summary>
public interface IRunningApp
{
    PhoneModel Model { get; }
    IClock Clock { get; }
    /// <summary>Completes when the launch script has run to its end (at once without one).</summary>
    Task ScriptDone { get; }
}

public sealed class WebApp : IRunningApp
{
    public required PhoneModel Model { get; init; }
    public required SimulatedPhone Phone { get; init; }
    public required IClock Clock { get; init; }
    /// <summary>Completes when the launch script has run to its end (at once without one).</summary>
    public required Task ScriptDone { get; init; }
}

/// <summary>
/// A test seam of the web build's phone: Tune changes the simulated phone's options (a refusing registrar, a slow registration), Wrap
/// puts a decorator between the model and the phone (a gate that holds a call pending). Production code passes none.
/// </summary>
public sealed record WebSeam(Action<SimulatedOptions>? Tune = null, Func<IWiseSipPhone, IWiseSipPhone>? Wrap = null);

public static partial class Web
{
    /// <summary>The time of the page for real: an IClock timer completes the task (not Task.Delay, R7).</summary>
    internal static Sleep RealSleep(IClock clock) => ms =>
    {
        var done = new TaskCompletionSource();
        clock.SetTimeout(() => done.SetResult(), ms);
        return done.Task;
    };

    /// <summary>
    /// The web build's phone: the real PhoneModel over a SimulatedPhone whose far end answers every call after 2 s (1003 answers
    /// as the references' helper did), launched by the address. Without clock= time is the system's.
    /// </summary>
    public static async Task<WebApp> StartWebApp(string search, WebSeam? seam = null)
    {
        var web = ParseWebLaunch(search ?? "");
        var launch = web.Launch;
        var manual = web.ClockStart is { } start ? new ManualClock(start) : null;
        IClock clock = manual ?? (IClock)new SystemClock(SynchronizationContext.Current);
        // What a real Core's counters looked like in the references (reference/video-call.png and hold.png): media 0.8 s after the answer,
        // 15 pictures and about 82 packets a second, a little behind on the receiving side, and none while held.
        var options = new SimulatedOptions
        {
            Clock = clock,
            Media = new MediaOverrides
            {
                StartDelayMs = 800, AudioLagMs = 100, VideoLagMs = 20, VideoPacketsPerFrame = 5.44, VideoBytesPerPacket = 1256,
                KeyframesSent = 2, PliSent = 1, PauseOnHold = true,
            },
        };
        seam?.Tune?.Invoke(options);
        var phone = new SimulatedPhone(options);
        IWiseSipPhone modelPhone = seam?.Wrap?.Invoke(phone) ?? phone;
        // The saved profiles live in memory only: on the web a password never reaches localStorage.
        AccountStore? store = null;
        if (web.Profiles is { } profiles)
        {
            store = await AccountStore.Open(new MemoryStorage(), new InMemorySecretStore());
            foreach (var p in profiles)
            {
                await store.Save(AccountProfiles.MakeDraft(
                    label: p.Label, user: p.User, password: p.Password, domain: PbxServer,
                    portText: PbxPort.ToString(System.Globalization.CultureInfo.InvariantCulture), register: p.On));
            }
        }
        // The far end of the references was a synthetic tone: the audio call's avatar pulses at this level (reference/audio-call.png).
        var model = await PhoneModel.Create(new PhoneModelOptions(modelPhone, Launch: launch, Store: store, Clock: clock, FarEndLevel: 0.25));
        if (web.Editor) model.ShowAccountEditor = true;
        var sleep = manual is not null ? ScriptRunner.VirtualSleep(manual) : RealSleep(clock);
        if (web.Incoming is { } incoming)
        {
            clock.SetTimeout(() =>
            {
                var key = model.DialSession?.Key;
                if (key is not null) phone.InjectIncoming(key, "sip:" + incoming.User + "@" + FarEndHost, true);
            }, incoming.Seconds * 1000);
        }
        var scriptDone = RunLaunchScript(model, phone, web, sleep);
        return new WebApp { Model = model, Phone = phone, Clock = clock, ScriptDone = scriptDone };
    }

    private static async Task RunLaunchScript(PhoneModel model, SimulatedPhone phone, WebLaunch web, Sleep sleep)
    {
        await sleep(0);
        if (web.Preview is { } preview) await model.InstallPreview(preview, async count => await phone.InstallPreviewCalls(count));
        await ScriptRunner.RunScript(model, web.Launch.Script, sleep);
    }
}
