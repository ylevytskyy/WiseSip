using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Media.Imaging;
using Avalonia.Threading;
using Avalonia.VisualTree;
using Demo.Core.Design;
using Demo.Core.Kit;
using Demo.Core.Model;
using Demo.Launch;

namespace Demo.Tests.Look;

/// <summary>
/// Opens the app headless the way Program does (through <see cref="AppLaunch"/>) in a named look state or from any tokens, and waits
/// for the launch to be done, as compare.ts openState waits for data-script="done". Must run on the UI thread ([AvaloniaFact]).
/// </summary>
public static class LookHarness
{
    public const int WindowWidth = 1180;
    public const int WindowHeight = 760;

    /// <summary>The longest a launch is waited for, in real time.</summary>
    public static readonly TimeSpan Cap = TimeSpan.FromSeconds(10);

    public static LookWindow Open(string state, IKeyValueStorage? storage = null, Func<ThemeMode?>? systemTheme = null, IReadOnlyList<string>? systemLanguages = null) =>
        OpenArgs(LookStates.Args(state), WindowWidth, WindowHeight, storage, systemTheme, systemLanguages);

    /// <summary>Starts the launch, shows the window at the size and waits until the launch is done (or, with waitDone false, only until it has started).</summary>
    public static LookWindow OpenArgs(IReadOnlyList<string> args, int width = WindowWidth, int height = WindowHeight, IKeyValueStorage? storage = null,
        Func<ThemeMode?>? systemTheme = null, IReadOnlyList<string>? systemLanguages = null, bool waitDone = true, WebSeam? seam = null)
    {
        var start = AppLaunch.Start(args, storage ?? new MemoryStorage(), systemTheme, systemLanguages, seam);
        PumpUntil(() => start.IsCompleted, "the launch to start");
        var launch = start.GetAwaiter().GetResult();
        var window = new MainWindow(launch) { Width = width, Height = height };
        var result = new LookWindow(window, launch);
        window.Show();
        if (waitDone) result.WaitDone();
        result.Pump();
        return result;
    }

    /// <summary>
    /// Runs the queued UI jobs. The headless dispatcher promotes its due timers only after it runs a job, so a no-op goes in each time:
    /// timer-driven UI then moves whatever else was queued.
    /// </summary>
    internal static void RunJobs()
    {
        Dispatcher.UIThread.Post(() => { }, DispatcherPriority.Background);
        Dispatcher.UIThread.RunJobs();
    }

    internal static void PumpUntil(Func<bool> condition, string what)
    {
        var until = DateTime.UtcNow + Cap;
        while (!condition())
        {
            RunJobs();
            if (condition()) return;
            if (DateTime.UtcNow > until) throw new TimeoutException($"timed out after {Cap.TotalSeconds:0} s waiting for {what}");
            Thread.Sleep(5);
        }
    }
}

/// <summary>An open window with its launch; disposing closes the window and the launch.</summary>
public sealed class LookWindow(MainWindow window, AppLaunch launch) : IDisposable
{
    public MainWindow Window { get; } = window;

    public AppLaunch Launch { get; } = launch;

    /// <summary>Runs the pending UI jobs and draws a frame.</summary>
    public void Pump()
    {
        LookHarness.RunJobs();
        AvaloniaHeadlessPlatform.ForceRenderTimerTick();
    }

    /// <summary>Pumps the UI thread until the launch is done (at most the harness cap of real time).</summary>
    public void WaitDone() => LookHarness.PumpUntil(() => Launch.Done, "the launch to be done (script run and settings open)");

    public Bitmap Capture()
    {
        Pump();
        return Window.CaptureRenderedFrame() ?? throw new InvalidOperationException("the headless window drew no frame");
    }

    /// <summary>The first control with this AutomationId, or null.</summary>
    public Control? Find(string id) => FindAll(id).FirstOrDefault();

    public IReadOnlyList<Control> FindAll(string id) =>
        Window.GetVisualDescendants().OfType<Control>().Where(c => AutomationProperties.GetAutomationId(c) == id).ToList();

    public void Dispose()
    {
        Window.Close();
        Launch.Dispose();
    }
}
