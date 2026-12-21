using Demo.Core.Kit;
using Demo.Core.Model;
using Demo.Core.Phone;
using Demo.Core.View;

namespace Demo.Core.Tests.Support;

// Port of platforms/expo/wise_sip_demo/src/model/testing/editorRig.ts.

public sealed class EditorRigOptions
{
    /// <summary>
    /// The saved profiles, in order (TS Partial&lt;AccountDraft&gt;[]): each changes a draft whose domain, port and password default
    /// to the test PBX and "pw", e.g. d =&gt; d with { User = "1171", Register = true }; it is saved with its password and switch.
    /// </summary>
    public IReadOnlyList<Func<AccountDraft, AccountDraft>>? Profiles { get; init; }

    public IKeyValueStorage? Storage { get; init; }
    public ISecretStore? Secrets { get; init; }
    public IReadOnlyList<string>? LaunchArgs { get; init; }

    /// <summary>Launch with --synthetic (the default); the sign-in form saves no profile then.</summary>
    public bool? Synthetic { get; init; }

    /// <summary>The simulated registrar (SimulatedPhone's option): a refusal for an account, or null to accept it.</summary>
    public Func<Account, (int? Status, string Reason)?>? Registrar { get; init; }
}

public sealed record EditorRigInstance(
    ManualClock Clock,
    SimulatedPhone Sim,
    PhoneModel Model,
    AccountStore Store,
    ISecretStore Secrets,
    IKeyValueStorage Storage,
    Func<double, Task> Advance,
    Func<ViewState> View);

public static class EditorRig
{
    /// <summary>A PhoneModel with saved profiles (not a command-line session), over a simulated phone and a manual clock.</summary>
    public static async Task<EditorRigInstance> MakeEditorRig(EditorRigOptions? options = null)
    {
        options ??= new EditorRigOptions();
        var clock = new ManualClock(Rig.Start);
        var sim = new SimulatedPhone(Rig.SimOptions(clock, options.Registrar is null ? null : new SimulatedOptions { Registrar = options.Registrar }));
        var secrets = options.Secrets ?? new InMemorySecretStore();
        var storage = options.Storage ?? new MemoryStorage();
        var store = await AccountStore.Open(storage, secrets);
        foreach (var p in options.Profiles ?? [])
            await store.Save(p(AccountProfiles.MakeDraft(domain: "127.0.0.1", portText: "5070", password: "pw")));
        var args = new List<string>();
        if (options.Synthetic != false) args.Add("--synthetic");
        args.AddRange(options.LaunchArgs ?? []);
        var launch = Launch.ParseLaunchArgs(args);
        var model = await PhoneModel.Create(new PhoneModelOptions(sim, Launch: launch, Store: store, Clock: clock));
        await Rig.Flush();
        async Task Advance(double ms)
        {
            clock.Advance(ms);
            await Rig.Flush();
        }
        return new EditorRigInstance(clock, sim, model, store, secrets, storage, Advance, () => ViewStateMapper.ToViewState(model));
    }
}
