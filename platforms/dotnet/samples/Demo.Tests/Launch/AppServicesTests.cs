using Avalonia.Headless.XUnit;
using Avalonia.Threading;
using Demo.Core;
using Demo.Core.Kit;
using Demo.Core.Model;
using Demo.Core.Phone;
using Demo.Launch;
using Demo.Tests.Look;
using Xunit;

namespace Demo.Tests.Launch;

/// <summary>The app wiring: which phone and which stores a command line gets, the UI-thread rule of the clock, the start-up failure and the shutdown on close.</summary>
public class AppServicesTests : IDisposable
{
    private readonly string _folder = Path.Combine(Path.GetTempPath(), "wisesip-appservices-" + Guid.NewGuid().ToString("N"));

    public void Dispose()
    {
        if (Directory.Exists(_folder)) Directory.Delete(_folder, recursive: true);
    }

    /// <summary>A phone that forwards to a SimulatedPhone and counts the Stop calls.</summary>
    private sealed class CountingPhone(IWiseSipPhone inner) : IWiseSipPhone
    {
        public int Stops;
        public Task CreateAccounts(AccountsOptions options) => inner.CreateAccounts(options);
        public Task<PhoneError?> Stop() { Stops++; return inner.Stop(); }
        public Task<IReadOnlyList<Account>> List() => inner.List();
        public Task<IReadOnlyList<CallInfo>> Calls() => inner.Calls();
        public Task<string> Add(Account account) => inner.Add(account);
        public Task Remove(string phone) => inner.Remove(phone);
        public Task<string> StartCall(string phone, string target, bool video) => inner.StartCall(phone, target, video);
        public Task Answer(string call, bool video) => inner.Answer(call, video);
        public Task Decline(string call) => inner.Decline(call);
        public Task HangUp(string call) => inner.HangUp(call);
        public Task Hold(string call) => inner.Hold(call);
        public Task Resume(string call) => inner.Resume(call);
        public Task SendDtmf(string call, string digits) => inner.SendDtmf(call, digits);
        public Task Merge(IReadOnlyList<string> calls) => inner.Merge(calls);
        public Task Split(string call) => inner.Split(call);
        public Task Focus(string call) => inner.Focus(call);
        public Task SetMuted(string phone, bool muted) => inner.SetMuted(phone, muted);
        public Task SetCameraEnabled(string phone, bool enabled) => inner.SetCameraEnabled(phone, enabled);
        public Task<CallStats?> Stats(string call) => inner.Stats(call);
        public Action Subscribe(Action<Demo.Core.Phone.PhoneEvent> listener) => inner.Subscribe(listener);
    }

    private static CountingPhone NewPhone() => new(new SimulatedPhone(new SimulatedOptions { Clock = new SystemClock(SynchronizationContext.Current) }));

    public static TheoryData<string, PhoneKind> Kinds() => new()
    {
        { "", PhoneKind.Real },
        { "script=wait=4,call=1003", PhoneKind.Real },
        { "accounts=1001:x server=127.0.0.1", PhoneKind.Real },
        { "clock=2026-01-01T07:05:13 profiles=x:1001:p:on", PhoneKind.Simulated },
        { "--simulated", PhoneKind.Simulated },
        { "preview=video", PhoneKind.Simulated },
    };

    [Theory(DisplayName = "Given a command line, when the services are made, then the phone kind is simulated for web-only keys and real otherwise")]
    [MemberData(nameof(Kinds))]
    public void Kind_follows_the_command_line(string line, PhoneKind expected)
    {
        var args = line.Length == 0 ? [] : line.Split(' ');
        var services = AppServices.Create(args, _folder);
        Assert.Equal(expected, services.Kind);
    }

    [Fact(DisplayName = "Given a simulated launch, when the services are made, then the storage is in memory and nothing is written to the data folder")]
    public async Task Simulated_uses_memory_storage()
    {
        var services = AppServices.Create(["clock=2026-01-01T07:05:13"], _folder);
        Assert.IsType<MemoryStorage>(services.Storage);
        await services.Storage.SetItem("theme", "dark");
        Assert.False(Directory.Exists(_folder));
    }

    [Fact(DisplayName = "Given a real launch with a data folder, when the services are made, then the storage is the JSON file inside it")]
    public void Real_uses_the_json_file_in_the_data_folder()
    {
        var services = AppServices.Create([], _folder);
        var json = Assert.IsType<JsonFileStorage>(services.Storage);
        Assert.Equal(Path.Combine(_folder, "settings.json"), json.Path);
    }

    [Fact(DisplayName = "Given no data folder on macOS, when a real launch is made, then the settings live in Library/Application Support/WiseSipDemo")]
    public void Real_default_folder_on_mac()
    {
        Assert.SkipUnless(OperatingSystem.IsMacOS(), "the default folder of the Mac app");
        var json = Assert.IsType<JsonFileStorage>(AppServices.Create([]).Storage);
        var expected = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), "Library", "Application Support", "WiseSipDemo", "settings.json");
        Assert.Equal(expected, json.Path);
    }

    [AvaloniaFact(DisplayName = "Given a real launch with accounts= over a simulated phone, when the script calls, then the account registers, the call becomes active and no DOTNET_CALL line is said before 30 pictures and 100 packets")]
    public void Real_launch_registers_and_calls_over_the_given_phone()
    {
        var phone = NewPhone();
        var lines = new List<string>();
        string[] args = ["accounts=1001:test1001", "server=127.0.0.1", "port=5070", "auto-register=1", "script=wait=1,call=1003"];
        var services = AppServices.Create(args, _folder, () => phone, lines.Add);
        var start = services.StartApp(args);
        LookHarness.PumpUntil(() => start.IsCompleted, "the app to start");
        var app = start.GetAwaiter().GetResult();
        Assert.IsType<LiveApp>(app);
        LookHarness.PumpUntil(() => app.Model.IsRegistered, "the account to register");
        LookHarness.PumpUntil(() => app.Model.IsCallActive, "the call to become active");
        Assert.Empty(lines);
        Assert.False(Directory.Exists(_folder));
        _ = app.Model.Shutdown();
    }

    private sealed class FaultingPhone(IWiseSipPhone inner) : IWiseSipPhone, Demo.Native.IPhoneFaultSource
    {
        public event Action<Exception>? Fault;
        public void Raise(Exception e) => Fault?.Invoke(e);
        public Task CreateAccounts(AccountsOptions options) => inner.CreateAccounts(options);
        public Task<PhoneError?> Stop() => inner.Stop();
        public Task<IReadOnlyList<Account>> List() => inner.List();
        public Task<IReadOnlyList<CallInfo>> Calls() => inner.Calls();
        public Task<string> Add(Account account) => inner.Add(account);
        public Task Remove(string phone) => inner.Remove(phone);
        public Task<string> StartCall(string phone, string target, bool video) => inner.StartCall(phone, target, video);
        public Task Answer(string call, bool video) => inner.Answer(call, video);
        public Task Decline(string call) => inner.Decline(call);
        public Task HangUp(string call) => inner.HangUp(call);
        public Task Hold(string call) => inner.Hold(call);
        public Task Resume(string call) => inner.Resume(call);
        public Task SendDtmf(string call, string digits) => inner.SendDtmf(call, digits);
        public Task Merge(IReadOnlyList<string> calls) => inner.Merge(calls);
        public Task Split(string call) => inner.Split(call);
        public Task Focus(string call) => inner.Focus(call);
        public Task SetMuted(string phone, bool muted) => inner.SetMuted(phone, muted);
        public Task SetCameraEnabled(string phone, bool enabled) => inner.SetCameraEnabled(phone, enabled);
        public Task<CallStats?> Stats(string call) => inner.Stats(call);
        public Action Subscribe(Action<Demo.Core.Phone.PhoneEvent> listener) => inner.Subscribe(listener);
    }

    [AvaloniaFact(DisplayName = "Given a real launch, when the phone reports a fault from a pool thread, then the events log shows a warning with the fault kind and no message text")]
    public void Phone_fault_reaches_the_events_log()
    {
        var phone = new FaultingPhone(new SimulatedPhone(new SimulatedOptions { Clock = new SystemClock(SynchronizationContext.Current) }));
        string[] args = ["accounts=1001:test1001"];
        var services = AppServices.Create(args, _folder, () => phone, _ => { });
        var start = services.StartApp(args);
        LookHarness.PumpUntil(() => start.IsCompleted, "the app to start");
        var app = start.GetAwaiter().GetResult();
        Task.Run(() => phone.Raise(new InvalidOperationException("hunter2-secret"))).GetAwaiter().GetResult();
        LookHarness.PumpUntil(() => app.Model.LogEntries.Any(l => l.Kind == LogKind.Warning && l.Text.Contains("InvalidOperationException", StringComparison.Ordinal)), "the fault in the events log");
        Assert.DoesNotContain(app.Model.LogEntries, l => l.Text.Contains("hunter2", StringComparison.Ordinal));
        _ = app.Model.Shutdown();
    }

    [AvaloniaFact(DisplayName = "Given a simulated launch, when the app starts, then it is the web app and its clock calls back on the UI thread")]
    public void Simulated_start_is_the_web_app()
    {
        var services = AppServices.Create(["profiles=x:1001:p:on"], _folder);
        var start = services.StartApp(["profiles=x:1001:p:on"]);
        LookHarness.PumpUntil(() => start.IsCompleted, "the app to start");
        var app = start.GetAwaiter().GetResult();
        Assert.IsType<WebApp>(app);
        AssertClockCallsBackOnThisThread(app.Clock);
    }

    [AvaloniaFact(DisplayName = "Given a real launch on the UI thread, when the app starts, then the Avalonia synchronization context is installed and the system clock calls back on the UI thread")]
    public void Real_start_clock_is_on_the_ui_thread()
    {
        Assert.Equal("AvaloniaSynchronizationContext", SynchronizationContext.Current?.GetType().Name);
        var services = AppServices.Create(["accounts=1001:test1001"], _folder, () => NewPhone());
        var start = services.StartApp(["accounts=1001:test1001"]);
        LookHarness.PumpUntil(() => start.IsCompleted, "the app to start");
        var app = start.GetAwaiter().GetResult();
        Assert.IsType<SystemClock>(app.Clock);
        AssertClockCallsBackOnThisThread(app.Clock);
        _ = app.Model.Shutdown();
    }

    [AvaloniaFact(DisplayName = "Given a start from a thread without the UI context, when the app starts, then it fails instead of making a clock that ticks on a pool thread")]
    public async Task Start_off_the_ui_thread_fails()
    {
        var services = AppServices.Create(["accounts=1001:test1001"], _folder, () => NewPhone());
        var error = await Task.Run(async () => await Record.ExceptionAsync(() => services.StartApp(["accounts=1001:test1001"])));
        Assert.IsType<InvalidOperationException>(error);
    }

    private static void AssertClockCallsBackOnThisThread(IClock clock)
    {
        var mine = Environment.CurrentManagedThreadId;
        int? seen = null;
        clock.SetTimeout(() => seen = Environment.CurrentManagedThreadId, 10);
        LookHarness.PumpUntil(() => seen is not null, "the clock to call back");
        Assert.True(seen == mine, "the clock called back on another thread");
    }

    [AvaloniaFact(DisplayName = "Given a start-up that throws, when the app starts, then the error is logged without the arguments, the exit code is 1 and no window opens")]
    public void Start_up_failure_is_surfaced()
    {
        var error = new StringWriter();
        var codes = new List<int>();
        var shown = 0;
        var run = App.StartUp(() => throw new InvalidOperationException("the phone is broken"), _ => shown++, codes.Add, error);
        LookHarness.PumpUntil(() => run.IsCompleted, "the start-up to end");
        run.GetAwaiter().GetResult();
        Assert.Contains("the phone is broken", error.ToString());
        Assert.Equal([1], codes);
        Assert.Equal(0, shown);
    }

    [AvaloniaFact(DisplayName = "Given a fault after the first await, when the app starts, then it is surfaced the same way")]
    public void Start_up_failure_after_an_await_is_surfaced()
    {
        var error = new StringWriter();
        var codes = new List<int>();
        var run = App.StartUp(async () => { await Task.Yield(); throw new InvalidOperationException("late"); }, _ => { }, codes.Add, error);
        LookHarness.PumpUntil(() => run.IsCompleted, "the start-up to end");
        Assert.Contains("late", error.ToString());
        Assert.Equal([1], codes);
    }

    [AvaloniaFact(DisplayName = "Given an open window, when it is closed, then the phone is stopped and a second Shutdown stops it no more")]
    public void Closing_the_window_stops_the_phone_once()
    {
        var phone = NewPhone();
        var args = new[] { "accounts=1001:test1001", "server=127.0.0.1", "auto-register=1" };
        var services = AppServices.Create(args, _folder, () => phone);
        var start = AppLaunch.Start(args, services.Storage, startApp: services.StartApp);
        LookHarness.PumpUntil(() => start.IsCompleted, "the launch to start");
        var launch = start.GetAwaiter().GetResult();
        var window = new MainWindow(launch);
        App.ShutdownOnClose(window, launch);
        window.Show();
        var closed = false;
        window.Closed += (_, _) => closed = true;
        window.Close();
        LookHarness.PumpUntil(() => closed, "the window to close");
        // The model stops the phone when the last account leaves and again at the end of Shutdown: what counts is that a second Shutdown adds nothing.
        var afterClose = phone.Stops;
        Assert.True(afterClose >= 1, "the phone was never stopped");
        var again = launch.Shutdown();
        LookHarness.PumpUntil(() => again.IsCompleted, "the second shutdown");
        Assert.Equal(afterClose, phone.Stops);
    }

    [AvaloniaFact(DisplayName = "Given a launch, when Shutdown is called twice, then both calls are the same shutdown and the phone is stopped no more after it")]
    public void Shutdown_twice_is_safe()
    {
        var phone = NewPhone();
        var args = new[] { "accounts=1001:test1001", "server=127.0.0.1", "auto-register=1" };
        var services = AppServices.Create(args, _folder, () => phone);
        var start = AppLaunch.Start(args, services.Storage, startApp: services.StartApp);
        LookHarness.PumpUntil(() => start.IsCompleted, "the launch to start");
        var launch = start.GetAwaiter().GetResult();
        var first = launch.Shutdown();
        var second = launch.Shutdown();
        LookHarness.PumpUntil(() => first.IsCompleted && second.IsCompleted, "both shutdowns");
        Assert.True(phone.Stops >= 1, "the phone was never stopped");
        Assert.Same(first, second);
        var afterBoth = phone.Stops;
        var third = launch.Shutdown();
        LookHarness.PumpUntil(() => third.IsCompleted, "the third shutdown");
        Assert.Equal(afterBoth, phone.Stops);
    }
}
