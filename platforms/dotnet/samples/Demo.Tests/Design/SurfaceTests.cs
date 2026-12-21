using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Demo.Design;
using Demo.Shell;
using Demo.Tests.Look;
using Avalonia.VisualTree;
using Xunit;

namespace Demo.Tests.Design;

public class SurfaceTests
{
    [AvaloniaFact(DisplayName = "capture=flat makes Surface.IsFlat true for every view under the shell")]
    public void FlatInherits()
    {
        using var window = LookHarness.Open("idle");
        var shell = window.Window.GetVisualDescendants().OfType<ShellView>().Single();
        Assert.True(Surface.GetIsFlat(shell));
        Assert.True(window.Window.GetVisualDescendants().OfType<Control>().Where(c => c != shell && shell.IsVisualAncestorOf(c)).All(Surface.GetIsFlat));
    }

    [AvaloniaFact(DisplayName = "without capture=flat the surface is glass")]
    public void GlassByDefault()
    {
        using var window = LookHarness.OpenArgs(["script=wait=1", "clock=" + LookStates.Clock]);
        var shell = window.Window.GetVisualDescendants().OfType<ShellView>().Single();
        Assert.False(Surface.GetIsFlat(shell));
    }
}
