using Demo.Core.View;

namespace Demo.Core.Kit;

public enum CommandId { ManageAccounts, VideoCall, AudioCall, Mute, Camera, Hold, Merge, HangUp, ToggleSidebar, ToggleInspector }

/// <summary>A Swift keyboardShortcut: the key and its modifiers (Command is Cmd, Control Ctrl, Option Opt). Code is KeyboardEvent.code.</summary>
public sealed record Shortcut(string Key, string Code, bool Command = false, bool Control = false, bool Option = false, bool Shift = false);

public sealed record Command(CommandId Id, string Title, Shortcut Shortcut, bool Enabled);

/// <summary>The part of a KeyboardEvent the shortcuts read.</summary>
public sealed record KeyInput(string Key, string Code, bool MetaKey, bool CtrlKey, bool AltKey, bool ShiftKey);

public static class Commands
{
    private static Shortcut Cmd(string key, string code, bool control = false, bool option = false, bool shift = false) =>
        new(key, code, Command: true, Control: control, Option: option, Shift: shift);

    /// <summary>
    /// Every item of the macOS menu bar (CallCommands in WiseSipDemoApp.swift), in menu order, with the title the Swift item has in this
    /// state and the Swift enabled rule: Video and Audio Call canCall; Hold isCallActive; Merge board.canMerge; Hang Up
    /// isCallActive || isRingingOut. Mute, Stop Video and the two pane items are always on.
    /// </summary>
    public static IReadOnlyList<Command> CommandsFor(ViewState state)
    {
        var call = state.Call;
        var focus = call.Rows.FirstOrDefault(r => r.Id == call.FocusId);
        var held = focus?.Mode == CallMode.Held || (call.Status is CallState.Active { Held: true });
        var ringingOut = call.Status is CallState.RingingOut;
        var active = ViewStates.IsCallActive(call);
        return
        [
            new(CommandId.ManageAccounts, "menuManageAccounts", Cmd(",", "Comma"), true),
            new(CommandId.VideoCall, "menuVideoCall", Cmd("d", "KeyD"), state.Dialer.CanCall),
            new(CommandId.AudioCall, "menuAudioCall", Cmd("d", "KeyD", shift: true), state.Dialer.CanCall),
            new(CommandId.Mute, call.Muted ? "menuUnmute" : "menuMute", Cmd("m", "KeyM", shift: true), true),
            new(CommandId.Camera, call.CameraEnabled ? "menuStopVideo" : "menuStartVideo", Cmd("v", "KeyV", shift: true), true),
            new(CommandId.Hold, held ? "menuResume" : "menuHold", Cmd("h", "KeyH", shift: true), active),
            new(CommandId.Merge, "callsActionMerge", Cmd("g", "KeyG", shift: true), call.CanMerge),
            new(CommandId.HangUp, ringingOut ? "menuCancelCall" : "menuHangUp", Cmd(".", "Period"), active || ringingOut),
            new(CommandId.ToggleSidebar, state.Window.ShowSidebar ? "menuHideDialer" : "menuShowDialer", Cmd("s", "KeyS", control: true), true),
            new(CommandId.ToggleInspector, state.Window.ShowInspector ? "menuHideInspector" : "menuShowInspector", Cmd("i", "KeyI", option: true), true),
        ];
    }

    /// <summary>Does what the menu item does; a disabled item does nothing.</summary>
    public static void PerformCommand(Command command, IActions actions)
    {
        if (!command.Enabled) return;
        switch (command.Id)
        {
            case CommandId.ManageAccounts: actions.OpenAccountEditor(); break;
            case CommandId.VideoCall: actions.Call(true); break;
            case CommandId.AudioCall: actions.Call(false); break;
            case CommandId.Mute: actions.ToggleMute(); break;
            case CommandId.Camera: actions.ToggleCamera(); break;
            case CommandId.Hold: actions.ToggleHold(); break;
            case CommandId.Merge: actions.Merge(); break;
            case CommandId.HangUp: actions.HangUp(); break;
            case CommandId.ToggleSidebar: actions.ToggleSidebar(); break;
            case CommandId.ToggleInspector: actions.ToggleInspector(); break;
        }
    }

    /// <summary>
    /// The modifiers a keyboard needs for a shortcut. On a Mac they are the Swift ones. Elsewhere Cmd becomes Ctrl, and Control and
    /// Option both become Alt: Ctrl+Alt+S and Ctrl+Alt+I.
    /// </summary>
    private static (bool Meta, bool Ctrl, bool Alt, bool Shift) Modifiers(Shortcut s, bool mac) =>
        mac ? (s.Command, s.Control, s.Option, s.Shift) : (false, s.Command, s.Control || s.Option, s.Shift);

    /// <summary>Which command a key press is, by the shortcuts of CommandsFor.</summary>
    public static CommandId? MatchShortcut(KeyInput e, bool mac)
    {
        // The enabled flag does not matter for the shortcut table; a state with nothing open gives it.
        foreach (var c in ShortcutTable)
        {
            var m = Modifiers(c.Shortcut, mac);
            if (e.MetaKey != m.Meta || e.CtrlKey != m.Ctrl || e.AltKey != m.Alt || e.ShiftKey != m.Shift) continue;
            // Option changes what a key types (Opt+I is a dead key): then the physical key decides.
            var same = e.AltKey ? e.Code == c.Shortcut.Code : e.Key.ToLowerInvariant() == c.Shortcut.Key;
            if (same) return c.Id;
        }
        return null;
    }

    /// <summary>The shortcut as a menu writes it: ⇧⌘D on a Mac, Ctrl+Shift+D elsewhere.</summary>
    public static string ShortcutLabel(Shortcut s, bool mac)
    {
        var key = s.Key.ToUpperInvariant();
        if (mac) return (s.Control ? "⌃" : "") + (s.Option ? "⌥" : "") + (s.Shift ? "⇧" : "") + (s.Command ? "⌘" : "") + key;
        var m = Modifiers(s, false);
        return string.Join("+", new[] { m.Ctrl ? "Ctrl" : "", m.Alt ? "Alt" : "", m.Shift ? "Shift" : "", key }.Where(x => x != ""));
    }

    // NOT-1:1 in form: the TS casts a stub; this is a minimal real ViewState.
    private static readonly IReadOnlyList<Command> ShortcutTable = CommandsFor(new ViewState(
        new ViewState.WindowState(true, true),
        new RegistrationState.Idle(),
        false,
        [],
        new SignInView("", "", "", "", false, false, false, null, [], null, false),
        new DialerView("", "", null, false, true, false),
        new ViewState.RecentsView([], 0),
        new CallView(new CallState.Idle(), null, null, [], null, false, [], false, true, false, false, 0, null),
        null,
        [],
        null,
        null));
}
