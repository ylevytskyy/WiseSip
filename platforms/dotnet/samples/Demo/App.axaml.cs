using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.ApplicationLifetimes;
using Avalonia.Markup.Xaml;
using Avalonia.Media;
using Demo.Launch;

namespace Demo;

public class App : Application
{
    /// <summary>
    /// The family the Expo web build gets through <c>-apple-system</c>: the macOS system UI font (SF, file /System/Library/Fonts/SFNS.ttf).
    /// Avalonia on macOS resolves this CoreText name to the glyph typeface "System Font" (the family name of SFNS.ttf).
    /// </summary>
    public const string MacSystemFont = ".AppleSystemUIFont";

    /// <summary>The builder every host (the app and the headless tests) starts from: this app, with its default font.</summary>
    public static AppBuilder CreateBuilder()
    {
        var builder = AppBuilder.Configure<App>();
        // On Windows (and elsewhere) the platform default stays.
        return OperatingSystem.IsMacOS()
            ? builder.With(new FontManagerOptions { DefaultFamilyName = MacSystemFont })
            : builder;
    }

    /// <summary>
    /// Runs the start-up and shows the window it makes. A start-up that fails (also after its first await) is not swallowed: the error goes
    /// to <paramref name="error"/> (its type and message only, never the command line) and the process exits with code 1.
    /// </summary>
    public static async Task StartUp(Func<Task<AppLaunch>> start, Action<AppLaunch> show, Action<int> exit, TextWriter error)
    {
        try
        {
            show(await start());
        }
        catch (Exception e)
        {
            error.WriteLine("WiseSipDemo could not start: " + e.GetType().Name + ": " + e.Message);
            exit(1);
        }
    }

    /// <summary>
    /// Closing the window first unregisters the accounts and stops the phone (bounded, see AppLaunch.Shutdown), then closes for real:
    /// the close is held back until then so the process does not exit with accounts still registered on the PBX.
    /// </summary>
    public static void ShutdownOnClose(Window window, AppLaunch launch)
    {
        var stopping = false;
        var stopped = false;
        window.Closing += async (_, e) =>
        {
            if (stopped) return;
            e.Cancel = true;
            if (stopping) return;
            stopping = true;
            await launch.Shutdown();
            stopped = true;
            window.Close();
        };
    }

    public override void Initialize() => AvaloniaXamlLoader.Load(this);

    public override void OnFrameworkInitializationCompleted()
    {
        if (ApplicationLifetime is IClassicDesktopStyleApplicationLifetime desktop)
        {
            // The launch starts on the UI thread, after the dispatcher exists: the model's system clock posts to this thread's context.
            _ = StartUp(
                async () =>
                {
                    var args = desktop.Args ?? [];
                    var services = AppServices.Create(args);
                    return await AppLaunch.Start(args, services.Storage, startApp: services.StartApp);
                },
                launch =>
                {
                    var window = new MainWindow(launch);
                    ShutdownOnClose(window, launch);
                    desktop.MainWindow = window;
                    window.Show();
                },
                code =>
                {
                    Environment.ExitCode = code;
                    desktop.Shutdown(code);
                },
                Console.Error);
        }
        base.OnFrameworkInitializationCompleted();
    }
}
