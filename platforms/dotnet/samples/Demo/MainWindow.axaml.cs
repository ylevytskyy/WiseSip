using Avalonia;
using Avalonia.Controls;
using Demo.Design;
using Demo.Launch;

namespace Demo;

public partial class MainWindow : Window
{
    public static readonly StyledProperty<string> ScriptStateProperty = AvaloniaProperty.Register<MainWindow, string>(nameof(ScriptState), "running");

    public MainWindow() => InitializeComponent();

    public MainWindow(AppLaunch launch) : this()
    {
        Launch = launch;
        // The palette and the language of this launch, for as long as the window lives.
        var theme = ThemeResources.Install(Application.Current!, launch);
        var loc = Loc.Bind(launch);
        Shell.Launch = launch;
        DataContext = launch.Observer;
        Demo.Shell.KeyboardCommands.Attach(this, () => launch.Observer.State, () => launch.Observer.Actions, Demo.Shell.KeyboardCommands.HostIsMac);
        ScriptState = launch.Done ? "done" : "running";
        launch.PropertyChanged += OnLaunchChanged;
        Closed += (_, _) =>
        {
            launch.PropertyChanged -= OnLaunchChanged;
            theme.Dispose();
            loc.Dispose();
        };
    }

    /// <summary>What the window was launched with.</summary>
    public AppLaunch? Launch { get; }

    /// <summary>"running" until the launch script has run and the settings are open, then "done" (the data-script marker of App.tsx).</summary>
    public string ScriptState
    {
        get => GetValue(ScriptStateProperty);
        private set => SetValue(ScriptStateProperty, value);
    }

    private void OnLaunchChanged(object? sender, System.ComponentModel.PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(AppLaunch.Done) && Launch is { } l) ScriptState = l.Done ? "done" : "running";
    }
}
