using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Avalonia.Threading;
using Avalonia.VisualTree;
using Demo.Core.L10n;
using Demo.Inspector;
using Demo.Tests.Look;
using Demo.Tests.Sidebar;
using Xunit;

namespace Demo.Tests.Inspector;

// platforms/expo/verify/e2e/inspector.spec.ts and events-log.spec.ts (the behaviour tests; the look cases are in LookTests).
public class InspectorTests
{
    private sealed class Clip : IClipboardService
    {
        public List<string> Texts { get; } = [];

        public Task SetText(string text)
        {
            Texts.Add(text);
            return Task.CompletedTask;
        }
    }

    // describe: inspector
    [AvaloniaFact(DisplayName = "the idle card of a ringing phone lists video, audio and source")]
    public void IdleCardListsVideoAudioAndSource()
    {
        using var window = LookHarness.Open("incoming");
        var inspector = window.Find("inspector") ?? throw new InvalidOperationException("no inspector");
        var texts = string.Join("\n", SidebarTests.TextsOf(inspector));
        Assert.Contains("H.264 · 640×480 · 15 fps", texts);
        Assert.Contains("G.711 · 8 kHz", texts);
        Assert.Contains("Test pattern and tone", texts);
        Assert.Contains("Live counters and charts appear here during a call.", texts);
    }

    [AvaloniaFact(DisplayName = "the events header counts the entries")]
    public void HeaderCountsTheEntries()
    {
        using (var video = LookHarness.Open("video-call"))
            Assert.Equal("6", Count(video));
        using (var hold = LookHarness.Open("hold"))
            Assert.Equal("7", Count(hold));
    }

    [AvaloniaFact(DisplayName = "the source row of a phone on camera and microphone is listed")]
    public void SourceRowOfTheCamera()
    {
        using var window = LookHarness.Open("idle");
        var card = window.Window.GetVisualDescendants().OfType<MediaCardView>().Single();
        card.Update(false);
        var texts = SidebarTests.TextsOf(card);
        Assert.Contains("Camera and microphone", texts);
        Assert.DoesNotContain("Test pattern and tone", texts);
    }

    private static string? Count(LookWindow window) =>
        SidebarTests.TextsOf(window.Find("events-count") ?? throw new InvalidOperationException("no events-count")).SingleOrDefault();

    [AvaloniaFact(DisplayName = "over an audio call the cards are two charts, over a video call four charts and the packet table")]
    public void CardsOverACall()
    {
        using (var audio = LookHarness.Open("audio-call"))
        {
            Assert.Equal(2, audio.FindAll("spark").Count);
            Assert.NotNull(audio.Find("stats-panel"));
        }
        using var video = LookHarness.Open("video-call");
        Assert.Equal(4, video.FindAll("spark").Count);
        var texts = SidebarTests.TextsOf(video.Find("stats-panel")!);
        Assert.Contains("Keyframes · PLI", texts);
        Assert.Contains("Video sent", texts);
    }

    // describe: events-log
    [AvaloniaFact(DisplayName = "Copy puts the events on the clipboard and Clear empties the log")]
    public void CopyAndClear()
    {
        using var window = LookHarness.OpenArgs(["accounts=1001:test1001", "theme=dark", "lang=en", "script=wait=2", "clock=" + LookStates.Clock]);
        var log = window.Window.GetVisualDescendants().OfType<EventsLogView>().Single();
        var clip = new Clip();
        log.Clipboard = clip;
        SidebarTests.Click(window, SidebarTests.Named(window, "Copy the events"));
        Assert.Matches(@"^\d\d:\d\d:\d\d WiseSipDemo started\n", Assert.Single(clip.Texts));
        Assert.NotEqual("0", Count(window));
        SidebarTests.Click(window, SidebarTests.Named(window, "Clear the events"));
        Assert.Equal("0", Count(window));
        Assert.DoesNotContain("WiseSipDemo started", SidebarTests.TextsOf(window.Find("inspector")!));
    }
}
