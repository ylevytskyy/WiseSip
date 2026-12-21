using System.ComponentModel;
using Avalonia;
using Avalonia.Platform;
using Demo.Core.Design;
using Demo.Core.Kit;
using Demo.Core.L10n;
using Demo.Core.Model;
using Demo.Core.View;
using KitSettings = Demo.Core.Kit.Settings;

namespace Demo.Launch;

/// <summary>
/// The launch seam (App.tsx:33-98): command-line tokens to the running phone model, the kept appearance settings, and the theme and
/// language in force. <see cref="Done"/> is the "data-script=done" marker: the launch script has run and the settings are open.
/// Start it where the UI thread's synchronization context exists (the model's clock posts to it). With startApp the app is whatever
/// that returns (the real phone, see <see cref="AppServices"/>); without it, the simulated web app.
/// </summary>
public sealed class AppLaunch : INotifyPropertyChanged, IDisposable
{
    private readonly Func<ThemeMode?> _systemTheme;
    private readonly IReadOnlyList<string> _systemLanguages;
    private Action? _unsubscribe;
    private Action? _unfollow;
    private bool _addressThemeWins = true;
    private bool _addressLanguageWins = true;
    private bool _scriptDone;
    private bool _disposed;
    private ThemeMode _theme;
    private Language _language;

    private AppLaunch(LaunchArguments arguments, string search, IRunningApp app, Func<ThemeMode?> systemTheme, IReadOnlyList<string> systemLanguages)
    {
        Search = search;
        Query = arguments.Query;
        App = app;
        Observer = new PhoneModelObserver(app.Model);
        _systemTheme = systemTheme;
        _systemLanguages = systemLanguages;
        _theme = ResolveTheme();
        _language = ResolveLanguage();
    }

    public event PropertyChangedEventHandler? PropertyChanged;

    public PhoneModelObserver Observer { get; }

    public IRunningApp App { get; }

    public Query Query { get; }

    /// <summary>The launch tokens as an address query ("?key=value&amp;..."): what keys the typed Query does not carry (insets=) are read from it.</summary>
    public string Search { get; }

    /// <summary>capture=flat: draw the flat surface, not the glass (all twelve look pictures).</summary>
    public bool Flat => Query.Flat;

    /// <summary>The kept theme and language; null until the storage has been read.</summary>
    public AppSettings? Settings { get; private set; }

    /// <summary>The launch script failed (a launch script that throws never becomes done).</summary>
    public Exception? ScriptFault { get; private set; }

    public ThemeMode Theme => _theme;

    public Language Language => _language;

    public ThemeChoice ThemeChoice => Settings?.Theme ?? ThemeChoice.System;

    public LanguageChoice LanguageChoice => Settings?.Language ?? LanguageChoice.System;

    public bool ScriptDone => _scriptDone;

    public bool Done => _scriptDone && Settings is not null;

    /// <summary>
    /// Runs the model of the arguments and opens the settings; returns once the model exists. The script and the settings finish
    /// on their own: wait for <see cref="Done"/>.
    /// </summary>
    public static async Task<AppLaunch> Start(IReadOnlyList<string> args, IKeyValueStorage storage, Func<ThemeMode?>? systemTheme = null, IReadOnlyList<string>? systemLanguages = null, WebSeam? seam = null,
        Func<IReadOnlyList<string>, Task<IRunningApp>>? startApp = null)
    {
        var arguments = LaunchArguments.Parse(args);
        var search = LaunchArguments.ToSearch(args);
        var app = startApp is null ? await Web.StartWebApp(search, seam) : await startApp(args);
        var launch = new AppLaunch(arguments, search, app, systemTheme ?? SystemTheme, systemLanguages ?? KitSettings.SystemLanguages());
        launch.FollowSystemTheme();
        _ = launch.OpenSettings(storage);
        _ = launch.WatchScript();
        return launch;
    }

    /// <summary>The operating system's colour scheme, as the platform reports it; null when it does not say.</summary>
    private static ThemeMode? SystemTheme() => Application.Current?.PlatformSettings?.GetColorValues().ThemeVariant switch
    {
        PlatformThemeVariant.Light => ThemeMode.Light,
        PlatformThemeVariant.Dark => ThemeMode.Dark,
        _ => null,
    };

    // System follows the operating system, also when it changes (menu.spec.ts: "System follows the operating system scheme").
    private void FollowSystemTheme()
    {
        if (Application.Current?.PlatformSettings is not { } platform) return;
        EventHandler<PlatformColorValues> changed = (_, _) => Avalonia.Threading.Dispatcher.UIThread.Post(RefreshSystem);
        platform.ColorValuesChanged += changed;
        _unfollow = () => platform.ColorValuesChanged -= changed;
    }

    private async Task OpenSettings(IKeyValueStorage storage)
    {
        var opened = await AppSettings.Open(storage);
        if (_disposed) return;
        Settings = opened;
        _unsubscribe = opened.Subscribe(Recompute);
        Recompute();
        Raise(nameof(Settings));
        Raise(nameof(Done));
    }

    private async Task WatchScript()
    {
        try
        {
            await App.ScriptDone;
        }
        catch (Exception e)
        {
            ScriptFault = e;
            Raise(nameof(ScriptFault));
            return;
        }
        if (_disposed) return;
        _scriptDone = true;
        Raise(nameof(ScriptDone));
        Raise(nameof(Done));
    }

    private ThemeMode ResolveTheme() => (_addressThemeWins ? Query.Theme : null) ?? KitSettings.ResolveTheme(ThemeChoice, _systemTheme());

    private Language ResolveLanguage() => (_addressLanguageWins ? Query.Lang : null) ?? KitSettings.ResolveLanguage(LanguageChoice, _systemLanguages);

    private void Recompute()
    {
        var theme = ResolveTheme();
        var language = ResolveLanguage();
        if (theme != _theme)
        {
            _theme = theme;
            Raise(nameof(Theme));
        }
        if (language != _language)
        {
            _language = language;
            Raise(nameof(Language));
        }
        Raise(nameof(ThemeChoice));
        Raise(nameof(LanguageChoice));
    }

    /// <summary>The menu's choice: it replaces the address's theme from now on and is kept.</summary>
    public void SetTheme(ThemeChoice choice)
    {
        _addressThemeWins = false;
        _ = Settings?.SetTheme(choice);
        Recompute();
    }

    public void SetLanguage(LanguageChoice choice)
    {
        _addressLanguageWins = false;
        _ = Settings?.SetLanguage(choice);
        Recompute();
    }

    /// <summary>The operating system's scheme or languages may have changed: read them again (the platform's ColorValuesChanged calls this).</summary>
    public void RefreshSystem() => Recompute();

    private void Raise(string name) => PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(name));

    /// <summary>The longest the phone is given to unregister its accounts when the window closes.</summary>
    public static readonly TimeSpan ShutdownLimit = TimeSpan.FromSeconds(5);

    private Task? _shutdown;

    /// <summary>
    /// The window is closing: unregisters every account and stops the phone (PhoneModel.Shutdown), bounded to <see cref="ShutdownLimit"/>.
    /// The model is shut down once; later calls get the same task. It never throws.
    /// </summary>
    public Task Shutdown() => _shutdown ??= ShutdownBounded();

    private async Task ShutdownBounded()
    {
        try
        {
            var work = App.Model.Shutdown();
            await Task.WhenAny(work, Task.Delay(ShutdownLimit));
            if (work.IsFaulted) _ = work.Exception;
        }
        catch
        {
            // the window is closing anyway; there is nothing left to tell
        }
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        _unsubscribe?.Invoke();
        _unfollow?.Invoke();
        Observer.Dispose();
    }
}
