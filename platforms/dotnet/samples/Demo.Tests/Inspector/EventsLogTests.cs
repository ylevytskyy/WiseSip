using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.Styling;
using Avalonia.Threading;
using Avalonia.VisualTree;
using Demo.Core;
using Demo.Core.Kit;
using Demo.Core.L10n;
using Demo.Core.View;
using Demo.Inspector;
using Demo.Tests.Look;
using Xunit;
using Avalonia.Headless;

namespace Demo.Tests.Inspector;

// inspector/__tests__/eventsLog.test.tsx: the events log alone, given a log and the actions.
public class EventsLogTests
{
    private static readonly LogEntryView[] Log =
    [
        new(1, "07:05:13", LogKind.Info, "WiseSipDemo started"),
        new(2, "07:05:20", LogKind.Call, "1001: call ended (localHangUp): ENDED reason=local-bye duration=2.0"),
    ];

    private sealed class Clip : IClipboardService
    {
        public List<string> Texts { get; } = [];

        public Task SetText(string text)
        {
            Texts.Add(text);
            return Task.CompletedTask;
        }
    }

    private sealed class Recording : IActions
    {
        public List<string> Calls { get; } = [];

        private readonly NoActions _none = new();

        public void ClearLog() => Calls.Add("clearLog");
        public void SetTarget(string text) => _none.SetTarget(text);
        public void TypeKey(string key) => _none.TypeKey(key);
        public void Backspace() => _none.Backspace();
        public void Call(bool video) => _none.Call(video);
        public void SetDialFrom(string accountId) => _none.SetDialFrom(accountId);
        public void SetSyntheticSource(bool on) => _none.SetSyntheticSource(on);
        public void Answer(string callId, bool video) => _none.Answer(callId, video);
        public void Decline(string callId) => _none.Decline(callId);
        public void HangUp(string? callId = null) => _none.HangUp(callId);
        public void Hold(string callId) => _none.Hold(callId);
        public void Resume(string callId) => _none.Resume(callId);
        public void ToggleHold() => _none.ToggleHold();
        public void Merge() => _none.Merge();
        public void Split(string callId) => _none.Split(callId);
        public void ToggleMute() => _none.ToggleMute();
        public void ToggleCamera() => _none.ToggleCamera();
        public void Redial(int recordId) => _none.Redial(recordId);
        public void ToggleSidebar() => _none.ToggleSidebar();
        public void ToggleInspector() => _none.ToggleInspector();
        public void Unregister() => _none.Unregister();
        public void SetSignIn(SignInFields fields) => _none.SetSignIn(fields);
        public void Register() => _none.Register();
        public void SelectSignInProfile(string profileId) => _none.SelectSignInProfile(profileId);
        public void CancelRegister() => _none.CancelRegister();
        public void OpenAccountEditor() => _none.OpenAccountEditor();
        public void CloseAccountEditor() => _none.CloseAccountEditor();
        public void SetRegister(string profileId, bool on) => _none.SetRegister(profileId, on);
        public Task<SaveResult> SaveProfile(AccountDraft draft) => _none.SaveProfile(draft);
        public Task DeleteProfile(string profileId) => _none.DeleteProfile(profileId);
        public Task<string> LoadPassword(string profileId) => _none.LoadPassword(profileId);
    }

    private sealed class Host(Window window, EventsLogView view) : IDisposable
    {
        public Window Window { get; } = window;

        public EventsLogView View { get; } = view;

        public Control Button(string label) =>
            Window.GetVisualDescendants().OfType<Control>().First(c => AutomationProperties.GetName(c) == label);

        public void Click(Control control)
        {
            var at = control.TranslatePoint(new Point(control.Bounds.Width / 2, control.Bounds.Height / 2), Window)!.Value;
            Window.MouseDown(at, MouseButton.Left);
            Window.MouseUp(at, MouseButton.Left);
            Dispatcher.UIThread.RunJobs();
        }

        public void Dispose() => Window.Close();
    }

    // Opens the app once (it installs the theme dictionaries and the language), then shows the log in a window of its own.
    private static Host Show(IReadOnlyList<LogEntryView> log, IActions actions, IClipboardService clipboard, LookWindow app)
    {
        _ = app;
        var view = new EventsLogView { Actions = actions, Clipboard = clipboard };
        view.Show(log);
        var window = new Window { Width = 287, Height = 500, RequestedThemeVariant = ThemeVariant.Dark, Content = view };
        window.Show();
        Dispatcher.UIThread.RunJobs();
        return new Host(window, view);
    }

    // describe: the events log of the inspector (Swift EventLogView)
    [AvaloniaFact(DisplayName = "copies every event, one line each with its time and its whole text")]
    public void CopiesEveryEvent()
    {
        using var app = LookHarness.Open("idle");
        var clip = new Clip();
        using var host = Show(Log, new Recording(), clip, app);
        host.Click(host.Button("Copy the events"));
        Assert.Equal(["07:05:13 WiseSipDemo started\n07:05:20 1001: call ended (localHangUp): ENDED reason=local-bye duration=2.0"], clip.Texts);
    }

    [AvaloniaFact(DisplayName = "offers neither Copy nor Clear while the log is empty")]
    public void OffersNothingWhileEmpty()
    {
        using var app = LookHarness.Open("idle");
        using var host = Show([], new Recording(), new Clip(), app);
        Assert.False(host.Button("Copy the events").IsEnabled);
        Assert.False(host.Button("Clear the events").IsEnabled);
    }

    [AvaloniaFact(DisplayName = "clears the log through the model")]
    public void ClearsThroughTheModel()
    {
        using var app = LookHarness.Open("idle");
        var actions = new Recording();
        using var host = Show(Log, actions, new Clip(), app);
        host.Click(host.Button("Clear the events"));
        Assert.Equal(["clearLog"], actions.Calls);
    }

    // describe: the events log keeps its place while a second ticks (ListSync)
    [AvaloniaFact(DisplayName = "a new entry leaves the scroll offset of a scrolled log alone")]
    public void ANewEntryKeepsTheScrollOffset()
    {
        using var app = LookHarness.Open("idle");
        var entries = Enumerable.Range(1, 30).Select(i => new LogEntryView(i, "07:05:13", LogKind.Call, "event number " + i)).ToList();
        using var host = Show(entries, new Recording(), new Clip(), app);
        var scroller = host.Window.GetVisualDescendants().OfType<ScrollViewer>().First();
        Assert.True(scroller.Extent.Height > scroller.Viewport.Height, "thirty entries must overflow the well");
        scroller.Offset = new Vector(0, 120);
        Dispatcher.UIThread.RunJobs();
        Assert.Equal(120, scroller.Offset.Y);
        var extentBefore = scroller.Extent.Height;
        host.View.Show([.. entries, new LogEntryView(31, "07:05:14", LogKind.Call, "event number 31")]);
        Dispatcher.UIThread.RunJobs();
        Assert.True(scroller.Extent.Height > extentBefore, "the new entry is in the list");
        Assert.Equal(120, scroller.Offset.Y);
    }

    // describe: logText (EventsLog.tsx)
    [AvaloniaFact(DisplayName = "a report line keeps the event's words and drops its counters")]
    public void ReportLineLosesItsCounters()
    {
        Assert.Equal("1001: call ended (localHangUp)", EventsLogView.LogText("1001: call ended (localHangUp): ENDED reason=local-bye duration=2.0"));
        Assert.Equal("WiseSipDemo started", EventsLogView.LogText("WiseSipDemo started"));
    }
}
