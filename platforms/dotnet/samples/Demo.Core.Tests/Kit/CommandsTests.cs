using Demo.Core.Kit;
using Demo.Core.Model;
using Demo.Core.Tests.Support;
using Demo.Core.View;
using Xunit;

namespace Demo.Core.Tests.Kit;

// Port of platforms/expo/wise_sip_demo/src/kit/__tests__/commands.test.ts (slice P5).
public class CommandsTests
{
    private const string Clock = "clock=2026-01-01T07:05:13";
    private const string One = "?accounts=1001:test1001&" + Clock;

    private static async Task<(WebApp App, IReadOnlyList<Command> Commands)> CommandsOf(string search, Action<WebApp>? after = null)
    {
        var app = await Web.StartWebApp(search);
        await app.ScriptDone;
        after?.Invoke(app);
        return (app, Demo.Core.Kit.Commands.CommandsFor(ViewStateMapper.ToViewState(app.Model)));
    }

    private static Command ById(IReadOnlyList<Command> commands, CommandId id) => commands.First(c => c.Id == id);

    private static CommandId[] EnabledIds(IReadOnlyList<Command> commands) => commands.Where(c => c.Enabled).Select(c => c.Id).ToArray();

    private static KeyInput Key(string k, string code = "", bool meta = false, bool ctrl = false, bool alt = false, bool shift = false) =>
        new(k, code, meta, ctrl, alt, shift);

    // describe: the menu commands of CallCommands in WiseSipDemoApp.swift
    [Fact(DisplayName = "lists them in menu order with their Swift titles and shortcuts")]
    public async Task ListsInMenuOrder()
    {
        var (_, commands) = await CommandsOf("");
        Assert.Equal(
            Dump.Of(new[]
            {
                new object[] { CommandId.ManageAccounts, "menuManageAccounts", "⌘," },
                [CommandId.VideoCall, "menuVideoCall", "⌘D"],
                [CommandId.AudioCall, "menuAudioCall", "⇧⌘D"],
                [CommandId.Mute, "menuMute", "⇧⌘M"],
                [CommandId.Camera, "menuStopVideo", "⇧⌘V"],
                [CommandId.Hold, "menuHold", "⇧⌘H"],
                [CommandId.Merge, "callsActionMerge", "⇧⌘G"],
                [CommandId.HangUp, "menuHangUp", "⌘."],
                [CommandId.ToggleSidebar, "menuHideDialer", "⌃⌘S"],
                [CommandId.ToggleInspector, "menuHideInspector", "⌥⌘I"],
            }),
            Dump.Of(commands.Select(c => new object[] { c.Id, c.Title, Demo.Core.Kit.Commands.ShortcutLabel(c.Shortcut, true) })));
    }

    [Fact(DisplayName = "with no account only the commands that need no call are enabled")]
    public async Task NoAccount()
    {
        var (_, commands) = await CommandsOf("");
        Assert.Equal(
            [CommandId.ManageAccounts, CommandId.Mute, CommandId.Camera, CommandId.ToggleSidebar, CommandId.ToggleInspector],
            EnabledIds(commands));
    }

    [Fact(DisplayName = "Video and Audio Call need a registered account, an idle line and a number")]
    public async Task CallNeedsNumber()
    {
        var empty = await CommandsOf(One + "&script=wait=3");
        Assert.DoesNotContain(CommandId.VideoCall, EnabledIds(empty.Commands));
        var typed = await CommandsOf(One + "&script=wait=3", app => app.Model.Actions.SetTarget("1003"));
        Assert.Equal(
            [CommandId.ManageAccounts, CommandId.VideoCall, CommandId.AudioCall, CommandId.Mute, CommandId.Camera, CommandId.ToggleSidebar, CommandId.ToggleInspector],
            EnabledIds(typed.Commands));
    }

    [Fact(DisplayName = "while the far end rings the command is Cancel Call and Hold stays off")]
    public async Task RingingOut()
    {
        var (_, commands) = await CommandsOf(One + "&script=wait=3,call=1003,wait=1");
        var hangUp = ById(commands, CommandId.HangUp);
        Assert.Equal("menuCancelCall", hangUp.Title);
        Assert.True(hangUp.Enabled);
        Assert.False(ById(commands, CommandId.Hold).Enabled);
        Assert.False(ById(commands, CommandId.VideoCall).Enabled);
    }

    [Fact(DisplayName = "in an answered call Hold and Hang Up are enabled, and Hold becomes Resume once held")]
    public async Task AnsweredHold()
    {
        var live = await CommandsOf(One + "&script=wait=3,call=1003,wait-calls=1,wait=4");
        var hold = ById(live.Commands, CommandId.Hold);
        Assert.Equal("menuHold", hold.Title);
        Assert.True(hold.Enabled);
        var hangUp = ById(live.Commands, CommandId.HangUp);
        Assert.Equal("menuHangUp", hangUp.Title);
        Assert.True(hangUp.Enabled);
        var held = await CommandsOf(One + "&script=wait=3,call=1003,wait-calls=1,wait=4,hold,wait=2");
        var resume = ById(held.Commands, CommandId.Hold);
        Assert.Equal("menuResume", resume.Title);
        Assert.True(resume.Enabled);
    }

    [Fact(DisplayName = "Merge is enabled only when the board can merge")]
    public async Task MergeOnlyWhenCanMerge()
    {
        var one = await CommandsOf(One + "&script=wait=3,call=1003,wait-calls=1,wait=4");
        Assert.False(ById(one.Commands, CommandId.Merge).Enabled);
        var two = await CommandsOf("?accounts=1001:test1001,1003:test1003&" + Clock + "&script=wait=3,call-from=1001:1005,call-from=1003:1005,wait-calls=2,wait=2");
        Assert.Equal(ViewStateMapper.ToViewState(two.App.Model).Call.CanMerge, ById(two.Commands, CommandId.Merge).Enabled);
        Assert.True(ById(two.Commands, CommandId.Merge).Enabled);
    }

    [Fact(DisplayName = "Mute, Stop Video and the pane commands change their titles with the state they toggle")]
    public async Task TitlesToggle()
    {
        var (_, commands) = await CommandsOf("", app =>
        {
            app.Model.Actions.ToggleMute();
            app.Model.Actions.ToggleCamera();
            app.Model.Actions.ToggleSidebar();
            app.Model.Actions.ToggleInspector();
        });
        CommandId[] these = [CommandId.Mute, CommandId.Camera, CommandId.ToggleSidebar, CommandId.ToggleInspector];
        Assert.Equal(
            ["menuUnmute", "menuStartVideo", "menuShowDialer", "menuShowInspector"],
            commands.Where(c => these.Contains(c.Id)).Select(c => c.Title).ToArray());
    }

    [Fact(DisplayName = "performs a command as its menu item would, and does nothing for a disabled one")]
    public async Task Performs()
    {
        var (app, commands) = await CommandsOf(One + "&script=wait=3", a => a.Model.Actions.SetTarget("1003"));
        Demo.Core.Kit.Commands.PerformCommand(ById(commands, CommandId.Mute), app.Model.Actions);
        Assert.True(app.Model.IsMuted);
        Demo.Core.Kit.Commands.PerformCommand(ById(commands, CommandId.ToggleSidebar), app.Model.Actions);
        Assert.False(app.Model.ShowSidebar);
        var idle = await CommandsOf("");
        Demo.Core.Kit.Commands.PerformCommand(ById(idle.Commands, CommandId.Hold), idle.App.Model.Actions);
        Demo.Core.Kit.Commands.PerformCommand(ById(idle.Commands, CommandId.VideoCall), idle.App.Model.Actions);
        Assert.Empty(ViewStateMapper.ToViewState(idle.App.Model).Call.Rows);
    }

    // describe: the shortcuts
    [Fact(DisplayName = "on a Mac match the Swift modifiers exactly")]
    public void MacMatches()
    {
        Assert.Equal(CommandId.VideoCall, Demo.Core.Kit.Commands.MatchShortcut(Key("d", meta: true), true));
        Assert.Equal(CommandId.AudioCall, Demo.Core.Kit.Commands.MatchShortcut(Key("D", meta: true, shift: true), true));
        Assert.Equal(CommandId.Mute, Demo.Core.Kit.Commands.MatchShortcut(Key("M", meta: true, shift: true), true));
        Assert.Equal(CommandId.Camera, Demo.Core.Kit.Commands.MatchShortcut(Key("V", meta: true, shift: true), true));
        Assert.Equal(CommandId.Hold, Demo.Core.Kit.Commands.MatchShortcut(Key("H", meta: true, shift: true), true));
        Assert.Equal(CommandId.Merge, Demo.Core.Kit.Commands.MatchShortcut(Key("G", meta: true, shift: true), true));
        Assert.Equal(CommandId.HangUp, Demo.Core.Kit.Commands.MatchShortcut(Key(".", meta: true), true));
        Assert.Equal(CommandId.ManageAccounts, Demo.Core.Kit.Commands.MatchShortcut(Key(",", meta: true), true));
        Assert.Equal(CommandId.ToggleSidebar, Demo.Core.Kit.Commands.MatchShortcut(Key("s", meta: true, ctrl: true), true));
        Assert.Equal(CommandId.ToggleInspector, Demo.Core.Kit.Commands.MatchShortcut(Key("ˆ", "KeyI", meta: true, alt: true), true));
    }

    [Fact(DisplayName = "ignore a key with a modifier too many or too few")]
    public void IgnoresWrongModifiers()
    {
        Assert.Null(Demo.Core.Kit.Commands.MatchShortcut(Key("d"), true));
        Assert.Null(Demo.Core.Kit.Commands.MatchShortcut(Key("d", meta: true, shift: true, alt: true), true));
        Assert.Null(Demo.Core.Kit.Commands.MatchShortcut(Key("s", meta: true), true));
        Assert.Null(Demo.Core.Kit.Commands.MatchShortcut(Key("d", ctrl: true), true));
    }

    [Fact(DisplayName = "off a Mac take Ctrl for Cmd, and Alt for the Control and Option of the two pane commands")]
    public void OffMac()
    {
        Assert.Equal(CommandId.VideoCall, Demo.Core.Kit.Commands.MatchShortcut(Key("d", ctrl: true), false));
        Assert.Equal(CommandId.AudioCall, Demo.Core.Kit.Commands.MatchShortcut(Key("D", ctrl: true, shift: true), false));
        Assert.Equal(CommandId.HangUp, Demo.Core.Kit.Commands.MatchShortcut(Key(".", ctrl: true), false));
        Assert.Equal(CommandId.ToggleSidebar, Demo.Core.Kit.Commands.MatchShortcut(Key("s", "KeyS", ctrl: true, alt: true), false));
        Assert.Equal(CommandId.ToggleInspector, Demo.Core.Kit.Commands.MatchShortcut(Key("i", "KeyI", ctrl: true, alt: true), false));
        Assert.Null(Demo.Core.Kit.Commands.MatchShortcut(Key("d", meta: true), false));
    }

    [Fact(DisplayName = "are written as the Mac menu writes them, and with Ctrl and Alt elsewhere")]
    public async Task Labels()
    {
        var (_, commands) = await CommandsOf("");
        Assert.Equal(
            ["Ctrl+,", "Ctrl+D", "Ctrl+Shift+D", "Ctrl+Shift+M", "Ctrl+Shift+V", "Ctrl+Shift+H", "Ctrl+Shift+G", "Ctrl+.", "Ctrl+Alt+S", "Ctrl+Alt+I"],
            commands.Select(c => Demo.Core.Kit.Commands.ShortcutLabel(c.Shortcut, false)).ToArray());
    }
}
