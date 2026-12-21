using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Demo.Core;
using Demo.Core.Kit;
using Demo.Core.View;
using Demo.Shell;
using Demo.Tests.Look;
using Avalonia.VisualTree;
using Xunit;

namespace Demo.Tests.Shell;

/// <summary>Port of e2e/shortcuts.spec.ts. Each test runs with Cmd (mac) and with Ctrl/Alt (not mac), as the TS runs on either keyboard.</summary>
public class KeyboardTests
{
    private static readonly string[] Plain = ["accounts=1001:test1001", "theme=dark", "lang=en", "capture=flat"];

    private sealed class Session : IDisposable
    {
        private readonly LookWindow _window;
        private readonly bool _mac;

        public Session(IReadOnlyList<string> args, bool mac)
        {
            _mac = mac;
            var before = KeyboardCommands.HostIsMac;
            KeyboardCommands.HostIsMac = mac;
            try { _window = LookHarness.OpenArgs(args); }
            finally { KeyboardCommands.HostIsMac = before; }
        }

        /// <summary>What the stage shows now: its visible texts (the call row, the hold notice, the control bar's labels, the idle title).</summary>
        public IReadOnlyList<string> Stage() =>
            (_window.Find("stage") ?? throw new InvalidOperationException("no stage")).GetVisualDescendants().OfType<TextBlock>()
                .Where(t => t.IsEffectivelyVisible).Select(t => t.Text).Where(t => !string.IsNullOrEmpty(t)).Select(t => t!).ToList();

        public ViewState State => _window.Launch.Observer.State;

        public IActions Actions => _window.Launch.Observer.Actions;

        public void Until(Func<ViewState, bool> condition, string what) => LookHarness.PumpUntil(() => condition(State), what);

        public void Online() => Until(s => s.IsRegistered, "the account to be online");

        /// <summary>The same key as the menu item has: Cmd on a Mac, Ctrl elsewhere.</summary>
        public void Press(string chord)
        {
            var parts = chord.Split('+');
            var mods = RawInputModifiers.None;
            foreach (var p in parts[..^1])
                mods |= p switch
                {
                    "Cmd" => _mac ? RawInputModifiers.Meta : RawInputModifiers.Control,
                    "Shift" => RawInputModifiers.Shift,
                    _ => throw new ArgumentException(p),
                };
            Send(parts[^1], mods);
        }

        /// <summary>The two pane keys: Ctrl+Cmd+S and Opt+Cmd+I on a Mac, Ctrl+Alt+S and Ctrl+Alt+I elsewhere.</summary>
        public void Pane(string letter) =>
            Send(letter, !_mac ? RawInputModifiers.Control | RawInputModifiers.Alt
                : letter == "s" ? RawInputModifiers.Control | RawInputModifiers.Meta : RawInputModifiers.Alt | RawInputModifiers.Meta);

        private void Send(string key, RawInputModifiers mods)
        {
            var (k, physical) = key switch
            {
                "," => (Key.OemComma, PhysicalKey.Comma),
                "." => (Key.OemPeriod, PhysicalKey.Period),
                _ => (Enum.Parse<Key>(key, true), Enum.Parse<PhysicalKey>(key.ToUpperInvariant())),
            };
            _window.Window.KeyPress(k, mods, physical, null);
            _window.Window.KeyRelease(k, mods, physical, null);
            _window.Pump();
        }

        public bool LogHas(string text) => State.Log.Any(l => l.Text.Contains(text, StringComparison.Ordinal));

        public string Title(CommandId id) => Commands.CommandsFor(State).First(c => c.Id == id).Title;

        public void Dispose() => _window.Dispose();
    }

    private static Session Start(bool mac, bool account = true) => new(account ? Plain : Plain[1..], mac);

    // describe: keyboard commands
    [AvaloniaTheory(DisplayName = "Cmd+D does nothing without a number and calls with video with one")]
    [InlineData(true)]
    [InlineData(false)]
    public void CmdDCalls(bool mac)
    {
        using var s = Start(mac);
        s.Online();
        s.Press("Cmd+d");
        Assert.False(s.LogHas("calling"));
        s.Actions.SetTarget("1003");
        s.Press("Cmd+d");
        s.Until(_ => s.LogHas("1001: calling 1003 (video)") && s.LogHas("1001: ringing at the far end"), "the video call to ring");
        Assert.DoesNotContain("Ready to call", s.Stage());
        s.Press("Cmd+.");
        s.Until(x => x.Call.Status is CallState.Idle, "Ready to call");
        Assert.Contains("Ready to call", s.Stage());
    }

    [AvaloniaTheory(DisplayName = "Cmd+Shift+D starts an audio call")]
    [InlineData(true)]
    [InlineData(false)]
    public void CmdShiftDAudio(bool mac)
    {
        using var s = Start(mac);
        s.Online();
        s.Actions.SetTarget("1003");
        s.Press("Cmd+Shift+d");
        s.Until(_ => s.LogHas("1001: call answered") && s.LogHas("1001: calling 1003"), "the audio call to be answered");
        Assert.False(s.LogHas("(video)"));
    }

    [AvaloniaTheory(DisplayName = "Cmd+Shift+M mutes and unmutes, Cmd+Shift+V stops and starts the video, with the menu words")]
    [InlineData(true)]
    [InlineData(false)]
    public void MuteAndVideo(bool mac)
    {
        using var s = Start(mac);
        s.Online();
        s.Actions.SetTarget("1003");
        s.Press("Cmd+d");
        s.Until(x => ViewStates.IsCallActive(x.Call), "the call clock");
        Assert.Equal("menuMute", s.Title(CommandId.Mute));
        s.Press("Cmd+Shift+m");
        Assert.True(s.State.Call.Muted);
        Assert.Contains("Unmute", s.Stage());
        Assert.Equal("menuUnmute", s.Title(CommandId.Mute));
        s.Press("Cmd+Shift+m");
        Assert.False(s.State.Call.Muted);
        Assert.Equal("menuMute", s.Title(CommandId.Mute));
        Assert.Contains("Mute", s.Stage());
        Assert.Equal("menuStopVideo", s.Title(CommandId.Camera));
        s.Press("Cmd+Shift+v");
        Assert.False(s.State.Call.CameraEnabled);
        Assert.Contains("Start video", s.Stage());
        Assert.Equal("menuStartVideo", s.Title(CommandId.Camera));
        s.Press("Cmd+Shift+v");
        Assert.True(s.State.Call.CameraEnabled);
        Assert.Equal("menuStopVideo", s.Title(CommandId.Camera));
    }

    [AvaloniaTheory(DisplayName = "Cmd+Shift+H holds and resumes, Cmd+. hangs up")]
    [InlineData(true)]
    [InlineData(false)]
    public void HoldAndHangUp(bool mac)
    {
        using var s = Start(mac);
        s.Online();
        s.Actions.SetTarget("1003");
        s.Press("Cmd+d");
        s.Until(x => ViewStates.IsCallActive(x.Call), "the call clock");
        s.Press("Cmd+Shift+h");
        s.Until(x => x.Call.Status is CallState.Active { Held: true }, "On hold");
        Assert.Contains("On hold", s.Stage());
        Assert.Contains("Resume", s.Stage());
        s.Press("Cmd+Shift+h");
        s.Until(x => x.Call.Status is CallState.Active { Held: false }, "On hold gone");
        Assert.DoesNotContain("On hold", s.Stage());
        s.Press("Cmd+.");
        s.Until(x => x.Call.Status is CallState.Idle, "Ready to call");
        Assert.Contains("Ready to call", s.Stage());
    }

    [AvaloniaTheory(DisplayName = "Cmd+. cancels a call that still rings; Hold does nothing while it rings")]
    [InlineData(true)]
    [InlineData(false)]
    public void CancelWhileRinging(bool mac)
    {
        using var s = Start(mac);
        s.Online();
        s.Actions.SetTarget("1003");
        s.Press("Cmd+d");
        s.Until(_ => s.LogHas("1001: ringing at the far end"), "ringing at the far end");
        s.Press("Cmd+Shift+h");
        Assert.False(s.LogHas("hold"));
        s.Press("Cmd+.");
        s.Until(x => x.Call.Status is CallState.Idle, "Ready to call");
        Assert.False(s.LogHas("hold"));
    }

    [AvaloniaTheory(DisplayName = "Ctrl+Cmd+S hides and shows the dialer, Opt+Cmd+I the statistics and events")]
    [InlineData(true)]
    [InlineData(false)]
    public void Panes(bool mac)
    {
        using var s = Start(mac);
        Assert.True(s.State.Window.ShowSidebar);
        s.Pane("s");
        Assert.False(s.State.Window.ShowSidebar);
        s.Pane("s");
        Assert.True(s.State.Window.ShowSidebar);
        Assert.True(s.State.Window.ShowInspector);
        s.Pane("i");
        Assert.False(s.State.Window.ShowInspector);
        s.Pane("i");
        Assert.True(s.State.Window.ShowInspector);
    }

    [AvaloniaTheory(DisplayName = "Cmd+, opens the account editor")]
    [InlineData(true)]
    [InlineData(false)]
    public void OpensEditor(bool mac)
    {
        using var s = Start(mac);
        Assert.Null(s.State.AccountEditor);
        s.Press("Cmd+,");
        Assert.NotNull(s.State.AccountEditor);
    }

    [AvaloniaTheory(DisplayName = "Cmd+Shift+G merges two calls when the board can")]
    [InlineData(true)]
    [InlineData(false)]
    public void Merges(bool mac)
    {
        using var s = new Session(["accounts=1001:test1001,1003:test1003", "script=wait=1,call-from=1001:1005,call-from=1003:1005,wait-calls=2", "theme=dark", "lang=en", "capture=flat"], mac);
        Assert.DoesNotContain(s.State.Call.Rows, r => r.Actions.Contains(CallAction.Split));
        s.Press("Cmd+Shift+g");
        s.Until(x => x.Call.Rows.Any(r => r.Actions.Contains(CallAction.Split)), "Split to show");
        Assert.Contains("Split", s.Stage());
    }

    // new: the rules of the handler that the TS keeps in the DOM event
    [AvaloniaFact(DisplayName = "a held-down shortcut runs once, a key that is no shortcut is left to the focused control")]
    public void RepeatsAndOthers()
    {
        using var s = Start(true);
        s.Online();
        var window = typeof(Session).GetField("_window", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance)!;
        var w = ((LookWindow)window.GetValue(s)!).Window;
        // An even number of presses: a repeat that ran would toggle the mute back off.
        for (var i = 0; i < 4; i++) w.KeyPress(Key.M, RawInputModifiers.Meta | RawInputModifiers.Shift, PhysicalKey.M, null);
        Assert.True(s.State.Call.Muted);
        w.KeyRelease(Key.M, RawInputModifiers.Meta | RawInputModifiers.Shift, PhysicalKey.M, null);
        w.KeyPress(Key.M, RawInputModifiers.None, PhysicalKey.M, "m");
        w.KeyRelease(Key.M, RawInputModifiers.None, PhysicalKey.M, "m");
        Assert.True(s.State.Call.Muted);
    }
}
