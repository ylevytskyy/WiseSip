using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Demo.Core.Kit;
using Demo.Core.View;

namespace Demo.Shell;

/// <summary>
/// Port of view/useKeyboardCommands.ts: a key press runs the command its menu item has, when that item would be enabled. The handler
/// tunnels, so a shortcut is the app's even while a text field has the focus (as the TS listens on window); a matched key is handled
/// whether or not its command is enabled. Cmd is the Command key on a Mac and Ctrl elsewhere (see <see cref="Commands.MatchShortcut"/>).
/// NOT-1:1 (useKeyboardCommands.ts:24,28): Avalonia 12.2.1 KeyEventArgs has no IsComposing and no IsRepeat. Composition is not
/// reported (the IME keys arrive as KeyTextInput, not as a chord with Cmd/Ctrl); a repeat is a KeyDown of a key that has not been
/// released since its last KeyDown.
/// </summary>
public static class KeyboardCommands
{
    /// <summary>The keyboard of this machine: Cmd on macOS, Ctrl elsewhere. A test may set it before the window opens.</summary>
    public static bool HostIsMac { get; set; } = OperatingSystem.IsMacOS();

    public static void Attach(Window window, Func<ViewState> state, Func<IActions> actions, bool mac)
    {
        var down = new HashSet<PhysicalKey>();
        window.AddHandler(InputElement.KeyDownEvent, (_, e) =>
        {
            var repeat = !down.Add(e.PhysicalKey);
            if (Commands.MatchShortcut(Input(e), mac) is not { } id) return;
            // The system has its own meaning for some of these; in the window they are the app's.
            e.Handled = true;
            if (repeat) return;
            var command = Commands.CommandsFor(state()).FirstOrDefault(c => c.Id == id);
            if (command is not null) Commands.PerformCommand(command, actions());
        }, RoutingStrategies.Tunnel);
        window.AddHandler(InputElement.KeyUpEvent, (_, e) => down.Remove(e.PhysicalKey), RoutingStrategies.Tunnel);
        window.Deactivated += (_, _) => down.Clear();
    }

    internal static KeyInput Input(KeyEventArgs e) =>
        new(TypedKey(e), Code(e.PhysicalKey),
            e.KeyModifiers.HasFlag(KeyModifiers.Meta), e.KeyModifiers.HasFlag(KeyModifiers.Control),
            e.KeyModifiers.HasFlag(KeyModifiers.Alt), e.KeyModifiers.HasFlag(KeyModifiers.Shift));

    /// <summary>The typed character, lower case: the key symbol when it is a printable character, else the one the Key names.</summary>
    private static string TypedKey(KeyEventArgs e)
    {
        if (e.KeySymbol is { Length: 1 } s && !char.IsControl(s[0])) return s.ToLowerInvariant();
        return e.Key switch
        {
            >= Key.A and <= Key.Z => ((char)('a' + (e.Key - Key.A))).ToString(),
            >= Key.D0 and <= Key.D9 => ((char)('0' + (e.Key - Key.D0))).ToString(),
            Key.OemComma => ",",
            Key.OemPeriod => ".",
            _ => e.Key.ToString().ToLowerInvariant(),
        };
    }

    /// <summary>The W3C KeyboardEvent.code of a physical key (the ones the shortcuts use and the other letters).</summary>
    private static string Code(PhysicalKey key) => key switch
    {
        >= PhysicalKey.A and <= PhysicalKey.Z => "Key" + key,
        PhysicalKey.Comma => "Comma",
        PhysicalKey.Period => "Period",
        _ => key.ToString(),
    };
}
