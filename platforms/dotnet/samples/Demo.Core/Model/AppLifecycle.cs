namespace Demo.Core.Model;

public static class AppLifecycle
{
    /// <summary>
    /// Starts the app and hands it to onStarted (port of launchApp, view/appLifecycle.ts). The returned action is the screen going away: it shuts
    /// the app's model down, which stops the phone, so no account stays registered. An app that starts after that is shut down at once and
    /// never handed over.
    /// </summary>
    public static Action Launch(Func<Task<IRunningApp>> start, Action<IRunningApp> onStarted)
    {
        var alive = true;
        IRunningApp? started = null;
        _ = Run();
        return () =>
        {
            alive = false;
            if (started is not null) _ = started.Model.Shutdown();
        };

        async Task Run()
        {
            var app = await start();
            started = app;
            if (alive) onStarted(app);
            else await app.Model.Shutdown();
        }
    }
}
