using Demo.Core;
using Demo.Core.Kit;
using Demo.Core.Model;
using Demo.Core.Phone;
using Demo.Native;
using Demo.Secrets;

namespace Demo.Launch;

/// <summary>
/// What the command line decides about the app: the phone (simulated or the WiseSip-backed one), the settings storage and how the app
/// starts. Simulated launches keep everything in memory, so a scripted capture never reads or writes the user's files or keychain.
/// A real launch keeps the profiles and appearance in one JSON file and the passwords in the OS secret store; a real launch with
/// accounts= is ephemeral and opens neither the saved profiles nor the secret store.
/// </summary>
/// <param name="StartApp">Starts the app of the given command line; call it on the UI thread (the clock posts to its context).</param>
public sealed record AppServices(PhoneKind Kind, IKeyValueStorage Storage, Func<IReadOnlyList<string>, Task<IRunningApp>> StartApp)
{
    /// <param name="dataFolder">Where a real launch keeps settings.json; default: the user's application data folder of this OS.</param>
    /// <param name="phoneForTests">Replaces the WiseSip-backed phone of a real launch.</param>
    /// <param name="log">Where DOTNET_CALL goes; default: standard output.</param>
    public static AppServices Create(IReadOnlyList<string> args, string? dataFolder = null, Func<IWiseSipPhone>? phoneForTests = null, Action<string>? log = null)
    {
        var kind = PhoneChoice.For(args);
        var sink = log ?? Console.Out.WriteLine;
        if (kind == PhoneKind.Simulated)
        {
            return new AppServices(kind, new MemoryStorage(), async lines =>
            {
                RequireUiContext();
                return await Web.StartWebApp(LaunchArguments.ToSearch(lines));
            });
        }
        var storage = new JsonFileStorage(Path.Combine(dataFolder ?? DefaultDataFolder(), "settings.json"));
        return new AppServices(kind, storage, async lines =>
        {
            var context = RequireUiContext();
            var launch = NativeLaunch.Parse(lines);
            AccountStore? store = launch.IsEphemeral ? null : await AccountStore.Open(storage, SecretStores.Create());
            var phone = phoneForTests?.Invoke() ?? new WiseSipAccountsPhone(AccountsFactory.Create, context);
            var app = await LiveApp.Start(launch, phone, store, new SystemClock(context), sink);
            // The faults come on pool threads; the model is touched on the UI context only.
            if (phone is IPhoneFaultSource faults)
                faults.Fault += e => context.Post(_ => app.Model.Log(PhoneFaults.Describe(e), LogKind.Warning), null);
            return app;
        });
    }

    /// <summary>~/Library/Application Support/WiseSipDemo on macOS (.NET would say ~/.config there), else ApplicationData/WiseSipDemo.</summary>
    public static string DefaultDataFolder() =>
        OperatingSystem.IsMacOS()
            ? Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), "Library", "Application Support", "WiseSipDemo")
            : Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "WiseSipDemo");

    // The system clock and the phone post to the context captured here: a pool thread has none, and a clock made there would tick on timer threads.
    private static SynchronizationContext RequireUiContext() =>
        SynchronizationContext.Current
        ?? throw new InvalidOperationException("The app must start on the UI thread, where the dispatcher's synchronization context exists.");
}
