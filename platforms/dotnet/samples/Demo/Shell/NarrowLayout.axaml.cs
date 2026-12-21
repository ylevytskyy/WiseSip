using Avalonia.Controls;

namespace Demo.Shell;

/// <summary>
/// The window below 1000 pt (Shell.tsx narrow branch): one pane, the stage, with the two panels over it. Which panel is open is
/// <see cref="ShellState.OpenPanelProperty"/>; the top bar's buttons and the dialer's call change it.
/// </summary>
public partial class NarrowLayout : UserControl
{
    public NarrowLayout() => InitializeComponent();
}
