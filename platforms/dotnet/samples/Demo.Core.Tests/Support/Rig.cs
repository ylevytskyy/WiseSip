using Demo.Core.Kit;
using Demo.Core.Model;
using Demo.Core.Phone;
using Demo.Core.View;

namespace Demo.Core.Tests.Support;

// Port of platforms/expo/wise_sip_demo/src/model/testing/rig.ts.

public sealed class RigOptions
{
    /// <summary>Users of the accounts launched (the first as --user, the rest as --account); all at 127.0.0.1:5070 with the password "pw".</summary>
    public IReadOnlyList<string>? Users { get; init; }

    /// <summary>Set members override the rig's simulated phone options (TS ...options.sim).</summary>
    public SimulatedOptions? Sim { get; init; }

    /// <summary>Changes the model's options (TS ...options.model), e.g. o =&gt; o with { FarEndLevel = 0.25 }.</summary>
    public Func<PhoneModelOptions, PhoneModelOptions>? Model { get; init; }

    public IReadOnlyList<string>? ExtraArgs { get; init; }

    /// <summary>Do not let the launch finish (the phones are not made yet) before returning.</summary>
    public bool NoSettle { get; init; }

    /// <summary>Launch with --synthetic (the default): the test pattern and tone, so no camera or microphone is asked for.</summary>
    public bool? Synthetic { get; init; }
}

public sealed record RigInstance(ManualClock Clock, SimulatedPhone Sim, PhoneModel Model, Func<double, Task> Advance, Func<ViewState> View);

public static class Rig
{
    /// <summary>2026-01-01 07:05:13 local time: the log shows clock times as local hours, minutes and seconds, as Swift does.</summary>
    public static readonly long Start = new DateTimeOffset(new DateTime(2026, 1, 1, 7, 5, 13, DateTimeKind.Local)).ToUnixTimeMilliseconds();

    /// <summary>
    /// Lets every promise that is waiting run (TS: 60 microtask turns). The Core's tasks complete synchronously, so this only
    /// keeps the TS shape.
    /// </summary>
    public static async Task Flush()
    {
        for (var i = 0; i < 60; i++) await Task.CompletedTask;
    }

    internal static SimulatedOptions SimOptions(ManualClock clock, SimulatedOptions? o) => new()
    {
        Clock = o?.Clock ?? clock,
        RegisterDelayMs = o?.RegisterDelayMs ?? 300,
        RingDelayMs = o?.RingDelayMs ?? 500,
        AnswerDelayMs = o?.AnswerDelayMs ?? 1500,
        Expires = o?.Expires,
        Registrar = o?.Registrar,
        FarEnd = o?.FarEnd,
        Media = o?.Media,
    };

    /// <summary>A PhoneModel over a simulated phone and a manual clock, launched with accounts as the command line would.</summary>
    public static async Task<RigInstance> MakeRig(RigOptions? options = null)
    {
        options ??= new RigOptions();
        var users = options.Users ?? ["1001", "1003"];
        var clock = new ManualClock(Start);
        var sim = new SimulatedPhone(SimOptions(clock, options.Sim));
        var args = new List<string> { "--user", users[0], "--password", "pw", "--server", "127.0.0.1", "--port", "5070", "--auto-register" };
        if (options.Synthetic != false) args.Add("--synthetic");
        foreach (var user in users.Skip(1))
        {
            args.Add("--account");
            args.Add(user + ":pw");
        }
        args.AddRange(options.ExtraArgs ?? []);
        var modelOptions = new PhoneModelOptions(sim, Launch: Launch.ParseLaunchArgs(args), Clock: clock);
        var model = await PhoneModel.Create(options.Model?.Invoke(modelOptions) ?? modelOptions);
        if (!options.NoSettle) await Flush();
        // Moves the clock and lets what that started finish.
        async Task Advance(double ms)
        {
            clock.Advance(ms);
            await Flush();
        }
        return new RigInstance(clock, sim, model, Advance, () => ViewStateMapper.ToViewState(model));
    }
}
