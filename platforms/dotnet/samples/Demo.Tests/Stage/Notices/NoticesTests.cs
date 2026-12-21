using Avalonia;
using Avalonia.Automation;
using Avalonia.Automation.Peers;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.Media;
using Avalonia.VisualTree;
using Demo.Core;
using Demo.Core.Design;
using Demo.Core.View;
using Demo.Design;
using Demo.Stage;
using Demo.Tests.Look;
using Xunit;

namespace Demo.Tests.Stage.Notices;

// view/stage/AudioCallView.tsx LastCallCard, LastCall, CallReport; view/stage/StageToast.tsx. The views are drawn alone in a window
// of their own over the real app's theme (the Stage frame slice composes them into StageCentreView and StageView).
public class NoticesTests
{
    private static string[] Args(string accounts, string script) =>
        ["accounts=" + accounts, "clock=" + LookStates.Clock, "theme=dark", "lang=en", "capture=flat", "script=" + script];

    private sealed class Clip(List<string> copied) : Demo.Inspector.IClipboardService
    {
        public Task SetText(string text)
        {
            copied.Add(text);
            return Task.CompletedTask;
        }
    }

    private static readonly RecentView NoCall = new(1, "sip:1003@127.0.0.1", Direction.Outgoing, true, "07:05:20", new CallOutcome.Failed("x"));

    private static RecentView Record(CallOutcome outcome, int id = 1) => NoCall with { Id = id, Outcome = outcome };

    private sealed class Hosted<T>(LookWindow app, Window host, T view) : IDisposable where T : Control
    {
        public LookWindow App { get; } = app;
        public Window Host { get; } = host;
        public T View { get; } = view;

        public IReadOnlyList<string> Texts => View.GetVisualDescendants().OfType<TextBlock>().Where(t => t.IsEffectivelyVisible).Select(t => t.Text).Where(t => !string.IsNullOrEmpty(t)).Select(t => t!).ToList();

        public Control? Named(string name) => View.GetVisualDescendants().OfType<Control>().FirstOrDefault(c => c.IsEffectivelyVisible && AutomationProperties.GetName(c) == name);

        public Control? Id(string id) => View.GetVisualDescendants().OfType<Control>().FirstOrDefault(c => c.IsEffectivelyVisible && AutomationProperties.GetAutomationId(c) == id);

        public void Click(Control control)
        {
            var at = control.TranslatePoint(new Point(control.Bounds.Width / 2, control.Bounds.Height / 2), Host) ?? throw new InvalidOperationException("not in the window");
            Host.MouseDown(at, MouseButton.Left);
            Host.MouseUp(at, MouseButton.Left);
            App.Pump();
        }

        public void Dispose()
        {
            Host.Close();
            App.Dispose();
        }
    }

    private static Hosted<T> Host<T>(LookWindow app, T view, bool observer) where T : Control
    {
        var host = new Window { Width = 600, Height = 500, Content = view };
        Surface.SetIsFlat(host, app.Launch.Flat);
        if (observer) view.DataContext = app.Launch.Observer;
        host.Show();
        app.Pump();
        return new Hosted<T>(app, host, view);
    }

    private static Hosted<LastCallCardView> Card(string state = "idle", RecentView? record = null, string? report = null)
    {
        var app = LookHarness.Open(state);
        var card = new LastCallCardView { Record = record, Report = report };
        return Host(app, card, observer: false);
    }

    private static Hosted<LastCallCardView> AfterACall()
    {
        var app = LookHarness.OpenArgs(Args("1001:test1001", "wait=2,call=1003,wait-calls=1,wait=2,hang-up"));
        return Host(app, new LastCallCardView(), observer: true);
    }

    private static Color ColourOf(Hosted<LastCallCardView> h, string text) =>
        Assert.IsType<SolidColorBrush>(h.View.GetVisualDescendants().OfType<TextBlock>().First(t => t.Text == text).Foreground).Color;

    // describe: the last-call card under the idle hero (Swift LastCallCard)
    [AvaloniaTheory(DisplayName = "tells a last call with its title, the peer and the line under it")]
    [InlineData("answered", "Call ended", "Lasted 0:42")]
    [InlineData("missed", "Missed call", "The caller hung up before you answered")]
    [InlineData("declined", "Call declined", "You declined this call")]
    [InlineData("cancelled", "Call cancelled", "You hung up before an answer")]
    [InlineData("failed", "Call failed", "486 Busy Here")]
    public void TellsALastCall(string kind, string title, string line)
    {
        CallOutcome outcome = kind switch
        {
            "answered" => new CallOutcome.Answered(42),
            "missed" => new CallOutcome.Missed(),
            "declined" => new CallOutcome.Declined(),
            "cancelled" => new CallOutcome.Cancelled(),
            _ => new CallOutcome.Failed("486 Busy Here"),
        };
        using var h = Card(record: Record(outcome));
        Assert.NotNull(h.Id("last-call"));
        Assert.Contains(title, h.Texts);
        Assert.Contains("1003", h.Texts);
        Assert.Contains(line, h.Texts);
    }

    [AvaloniaFact(DisplayName = "draws a missed call in red and a declined one in amber")]
    public void DrawsMissedInRedAndDeclinedInAmber()
    {
        using var missed = Card(record: Record(new CallOutcome.Missed()));
        Assert.Equal(ThemeResources.ColorOf(Palettes.Dark.Red), ColourOf(missed, "Missed call"));
        using var declined = Card(record: Record(new CallOutcome.Declined()));
        Assert.Equal(ThemeResources.ColorOf(Palettes.Dark.Amber), ColourOf(declined, "Call declined"));
    }

    [AvaloniaFact(DisplayName = "offers the report of an answered last call and shows it as a table of counters")]
    public void OffersTheReportAsATable()
    {
        const string line = "ENDED reason=local-bye duration=2.0 rtp_received=101";
        var copied = new List<string>();
        using var h = Card(record: Record(new CallOutcome.Answered(2)), report: line);
        h.View.Clipboard = new Clip(copied);
        Assert.Null(h.Id("call-report"));
        h.Click(h.Named("Report") ?? throw new InvalidOperationException("no Report button"));
        var report = h.Id("call-report") ?? throw new InvalidOperationException("no report");
        var inside = report.GetVisualDescendants().OfType<TextBlock>().Select(t => t.Text).Where(t => !string.IsNullOrEmpty(t)).ToList();
        Assert.Equal(["Call report", "Copy", "reason", "local-bye", "duration", "2.0", "rtp received", "101"], inside);
        h.Click(h.Named("Copy") ?? throw new InvalidOperationException("no Copy button"));
        Assert.Equal([line], copied);
        h.Click(h.Named("Report")!);
        Assert.Null(h.Id("call-report"));
    }

    [AvaloniaFact(DisplayName = "offers no report for a call that was not answered, nor when the Core gave none")]
    public void OffersNoReportWithoutAnAnsweredCallAndALine()
    {
        using var missed = Card(record: Record(new CallOutcome.Missed()), report: "ENDED duration=2.0");
        Assert.Null(missed.Named("Report"));
        using var noLine = Card(record: Record(new CallOutcome.Answered(2)));
        Assert.Null(noLine.Named("Report"));
    }

    [AvaloniaFact(DisplayName = "shows no card before the first call")]
    public void ShowsNoCardBeforeTheFirstCall()
    {
        using var app = LookHarness.Open("idle");
        using var h = Host(app, new LastCallCardView(), observer: true);
        Assert.Empty(app.Launch.Observer.State.Recents.Records);
        Assert.Null(h.Id("last-call"));
    }

    // describe: after a call the idle stage tells how it went (last-call.spec.ts)
    [AvaloniaFact(DisplayName = "after a call the idle stage tells how it went")]
    public void AfterACallTheCardTellsHowItWent()
    {
        using var h = AfterACall();
        var card = h.Id("last-call") ?? throw new InvalidOperationException("no card");
        Assert.True(card.Bounds.Width > 0 && card.Bounds.Width <= 420);
        Assert.Contains("Call ended", h.Texts);
        Assert.Contains("1003", h.Texts);
        Assert.Matches(@"^Lasted 0:0[1-4]$", h.Texts.First(t => t.StartsWith("Lasted", StringComparison.Ordinal)));
        Assert.Null(h.Id("call-report"));
        h.Click(h.Named("Report") ?? throw new InvalidOperationException("no Report button"));
        var report = h.Id("call-report") ?? throw new InvalidOperationException("no report");
        var inside = report.GetVisualDescendants().OfType<TextBlock>().Select(t => t.Text).ToList();
        Assert.Contains("Call report", inside);
        Assert.Contains("duration", inside);
        var copied = new List<string>();
        h.View.Clipboard = new Clip(copied);
        h.Click(h.Named("Copy")!);
        Assert.Matches(@"^ENDED reason=local-bye duration=", Assert.Single(copied));
    }

    // describe: the toast over the stage (Swift StageView toast)
    private static Hosted<StageToastView> Toast(ToastView? toast, string state = "idle")
    {
        var app = LookHarness.Open(state);
        return Host(app, new StageToastView { Toast = toast }, observer: false);
    }

    [AvaloniaFact(DisplayName = "shows the toast of the state in words, its arguments filled in")]
    public void ShowsTheToastInWords()
    {
        using var h = Toast(new ToastView("toastHoldRefused", ["merged"], "exclamationmark.triangle.fill"));
        Assert.NotNull(h.Id("toast"));
        Assert.Contains("The hold or resume was refused (merged)", h.Texts);
    }

    [AvaloniaFact(DisplayName = "is announced to a screen reader and lets touches through to the calls under it")]
    public void IsAnnouncedAndInert()
    {
        using var h = Toast(new ToastView("toastMissedCall", [], "phone.arrow.down.left"));
        var alert = h.View.GetVisualDescendants().OfType<Control>().FirstOrDefault(c => AutomationProperties.GetLiveSetting(c) == AutomationLiveSetting.Polite)
                    ?? throw new InvalidOperationException("no live region");
        Assert.Equal("Missed call", AutomationProperties.GetName(alert));
        var layer = h.Id("toast-layer") ?? throw new InvalidOperationException("no toast layer");
        Assert.False(layer.IsHitTestVisible);
    }

    [AvaloniaFact(DisplayName = "shows no toast while the state has none")]
    public void ShowsNoToastWhileTheStateHasNone()
    {
        using var h = Toast(null);
        Assert.Null(h.Id("toast"));
    }

    // describe: toast.spec.ts
    [AvaloniaFact(DisplayName = "the toast leaves by itself after 4 seconds (Swift Toast)")]
    public void TheToastClearsAfterFourSeconds()
    {
        using var app = LookHarness.OpenArgs(Args("1001:test1001,1002:test1002", "wait=2,call-from=1001:1003,call-from=1002:1004,wait-calls=2,merge,wait=1,hold=1001"));
        using var h = Host(app, new StageToastView(), observer: true);
        var clock = Assert.IsType<Demo.Core.Phone.ManualClock>(app.Launch.App.Clock);
        Assert.NotNull(h.Id("toast"));
        clock.Advance(3900);
        app.Pump();
        Assert.NotNull(h.Id("toast"));
        clock.Advance(200);
        app.Pump();
        Assert.Null(app.Launch.Observer.State.Toast);
        Assert.Null(h.Id("toast"));
    }

    // The notices drawn in the whole app, saved for a look by eye (.logs/dotnet-demo/notices-*.png); the assertion is that each exists.
    [AvaloniaFact(DisplayName = "the last-call card, the call report and the toast are drawn in the app window")]
    public void TheNoticesAreDrawnInTheAppWindow()
    {
        var logs = Path.Combine(RepoRoot(), ".logs", "dotnet-demo");
        Directory.CreateDirectory(logs);
        using (var app = LookHarness.OpenArgs(Args("1001:test1001", "wait=2,call=1003,wait-calls=1,wait=2,hang-up")))
        {
            Assert.NotNull(app.Find("last-call"));
            app.Capture().Save(Path.Combine(logs, "notices-last-call.png"), Avalonia.Media.Imaging.PngBitmapEncoderOptions.Default);
            Sidebar.SidebarTests.Click(app, Sidebar.SidebarTests.Named(app, "Report"));
            Assert.NotNull(app.Find("call-report"));
            app.Capture().Save(Path.Combine(logs, "notices-report.png"), Avalonia.Media.Imaging.PngBitmapEncoderOptions.Default);
        }
        using (var app = LookHarness.OpenArgs(Args("1001:test1001,1002:test1002", "wait=2,call-from=1001:1003,call-from=1002:1004,wait-calls=2,merge,wait=1,hold=1001")))
        {
            Assert.NotNull(app.Find("toast"));
            app.Capture().Save(Path.Combine(logs, "notices-toast.png"), Avalonia.Media.Imaging.PngBitmapEncoderOptions.Default);
        }
        Assert.True(File.Exists(Path.Combine(logs, "notices-toast.png")));
    }

    private static string RepoRoot()
    {
        for (var dir = new DirectoryInfo(AppContext.BaseDirectory); dir != null; dir = dir.Parent)
            if (Directory.Exists(Path.Combine(dir.FullName, "specs")) && Directory.Exists(Path.Combine(dir.FullName, "platforms")))
                return dir.FullName;
        throw new DirectoryNotFoundException("repository root not found above " + AppContext.BaseDirectory);
    }

    [AvaloniaFact(DisplayName = "a refused hold shows a toast over the stage")]
    public void ARefusedHoldShowsAToast()
    {
        using var app = LookHarness.OpenArgs(Args("1001:test1001,1002:test1002", "wait=2,call-from=1001:1003,call-from=1002:1004,wait-calls=2,merge,wait=1,hold=1001"));
        using var h = Host(app, new StageToastView(), observer: true);
        var state = app.Launch.Observer.State.Toast;
        Assert.NotNull(state);
        Assert.NotNull(h.Id("toast"));
        Assert.Contains("The hold or resume was refused (merged)", h.Texts);
    }
}
