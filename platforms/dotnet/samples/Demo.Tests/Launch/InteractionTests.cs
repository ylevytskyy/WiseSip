using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Avalonia.VisualTree;
using Demo.Core.L10n;
using Demo.Tests.Look;
using Demo.Tests.Sidebar;
using Xunit;

namespace Demo.Tests.Launch;

/// <summary>e2e/interaction.spec.ts, "buttons in the browser" (the second test is in AppLaunchTests): real clicks on the real controls.</summary>
public class InteractionTests
{
    private static IReadOnlyList<string> Visible(Control root) =>
        root.GetVisualDescendants().OfType<TextBlock>().Where(t => t.IsEffectivelyVisible).Select(t => t.Text).Where(t => !string.IsNullOrEmpty(t)).Select(t => t!).ToList();

    private static IReadOnlyList<Control> Buttons(Control root, string name) =>
        root.GetVisualDescendants().OfType<Control>().Where(c => c.IsEffectivelyVisible && AutomationProperties.GetName(c) == name).ToList();

    // describe: buttons in the browser
    [AvaloniaFact(DisplayName = "type a number, call with Video, hold, then end: the call row, On hold, the idle stage and a Recents entry")]
    public void TypeANumberCallHoldAndEnd()
    {
        // No script and no clock: the app runs on real time over the simulated phone (it registers in 0.3 s, rings after 0.5 s, answers 1.5 s after that).
        using var w = LookHarness.OpenArgs(["accounts=1001:test1001", "theme=dark", "lang=en", "capture=flat"]);
        var sidebar = w.Find("sidebar")!;
        var stage = w.Find("stage")!;
        LookHarness.PumpUntil(() => Visible(stage).Contains("Ready to call"), "Ready to call");
        Assert.Contains("Calls of this session appear here.", Visible(sidebar));

        foreach (var key in "1003") SidebarTests.Click(w, Buttons(sidebar, key.ToString()).First());
        Assert.Equal("1003", Assert.IsType<TextBox>(Buttons(sidebar, Strings.T("dialerTargetPlaceholder")).First()).Text);
        SidebarTests.Click(w, Buttons(sidebar, "Video call").First());

        // The call row: the far end and its clock, once the far end has answered.
        LookHarness.PumpUntil(() => Visible(stage).Contains("1003") && w.FindAll("call-clock").Any(c => c.IsEffectivelyVisible), "the call row with its clock");

        // The row has its own Hold; the control bar's is the last.
        SidebarTests.Click(w, Buttons(stage, "Hold").Last());
        LookHarness.PumpUntil(() => Visible(stage).Contains("On hold"), "On hold");

        SidebarTests.Click(w, Buttons(stage, "End").Last());
        LookHarness.PumpUntil(() => Visible(stage).Contains("Ready to call"), "Ready to call again");
        Assert.DoesNotContain("Calls of this session appear here.", Visible(sidebar));
        // The TS row is a button named by its text (the peer, then the length and time), which the spec matches as /1003 .*0:0\d/.
        var recent = w.FindAll("recent-row").Where(r => System.Text.RegularExpressions.Regex.IsMatch(string.Join(" ", Visible(r)), @"1003 .*0:0\d")).ToList();
        Assert.Single(recent);
    }
}
