using Avalonia.Headless.XUnit;
using Avalonia.Media.Imaging;
using Demo.Core.View.Layout;
using Demo.Shell;
using Demo.Tests.Editor;
using Demo.Tests.Shell.Narrow;
using Demo.Tests.Sidebar;
using Xunit;
using Panel = Demo.Core.View.Layout.Panel;

namespace Demo.Tests.Look;

/// <summary>
/// The narrow renders for a person to look at: the stage alone, the sidebar panel open and the inspector panel open, idle and in a
/// call, at 390x844 and 820x1180, saved as .logs/dotnet-demo/narrow/&lt;w&gt;x&lt;h&gt;.&lt;state&gt;.png. They assert only the size and that
/// the picture is not blank; the look of the narrow layout is judged against the Expo pictures by eye (there are no reference
/// pictures to measure).
/// </summary>
public class NarrowRenderTests
{
    private const string One = "accounts=1001:test1001";

    public static TheoryData<int, int, string, string> Cases()
    {
        var data = new TheoryData<int, int, string, string>();
        foreach (var (w, h) in new[] { (390, 844), (820, 1180) })
        {
            foreach (var state in new[] { "idle", "call" })
                foreach (var shown in new[] { "stage", "sidebar", "inspector" }) data.Add(w, h, state, shown);
            // The account editor on a phone: the list page, then the form pushed on it.
            foreach (var shown in new[] { "list", "form" }) data.Add(w, h, "editor", shown);
        }
        return data;
    }

    private static string OutDir()
    {
        for (var dir = new DirectoryInfo(AppContext.BaseDirectory); dir != null; dir = dir.Parent)
            if (Directory.Exists(Path.Combine(dir.FullName, "specs")) && Directory.Exists(Path.Combine(dir.FullName, "platforms")))
                return Path.Combine(dir.FullName, ".logs", "dotnet-demo", "narrow");
        throw new DirectoryNotFoundException("repository root (a folder with specs/ and platforms/) not found above " + AppContext.BaseDirectory);
    }

    [Trait("Category", "Look")]
    [AvaloniaTheory(DisplayName = "narrow render")]
    [MemberData(nameof(Cases))]
    public void Renders(int width, int height, string state, string shown)
    {
        if (state == "editor")
        {
            RenderEditor(width, height, shown);
            return;
        }
        var script = state == "idle" ? "script=wait=3" : "script=wait=3,call=1003,wait-calls=1,wait=4";
        using var window = NarrowHost.Open(false, width, height, One, script);
        var shell = NarrowHost.Shell(window);
        if (shown != "stage") ShellState.Toggle(shell, shown == "sidebar" ? Panel.Sidebar : Panel.Inspector);
        using var frame = window.Capture();
        Assert.Equal((width, height), (frame.PixelSize.Width, frame.PixelSize.Height));
        var rgba = LookCompare.ToRgba(frame, out var w, out var h);
        var distinct = new HashSet<int>();
        for (var i = 0; i + 3 < rgba.Length && distinct.Count < 16; i += 4) distinct.Add(rgba[i] | rgba[i + 1] << 8 | rgba[i + 2] << 16);
        Assert.True(distinct.Count >= 16, $"the {w}x{h} picture is blank ({distinct.Count} colours)");
        Save(frame, width, height, state, shown);
    }

    private static void RenderEditor(int width, int height, string shown)
    {
        using var window = LookHarness.OpenArgs(["profiles=" + LookStates.EditorProfiles, "editor=1", "theme=dark", "lang=en"], width, height);
        if (shown == "form") SidebarTests.Click(window, AccountEditorTests.Named(AccountEditorTests.Sheet(window), "Bob (1172)"));
        using var frame = window.Capture();
        Assert.Equal((width, height), (frame.PixelSize.Width, frame.PixelSize.Height));
        Save(frame, width, height, "editor", shown);
    }

    private static void Save(Bitmap frame, int width, int height, string state, string shown)
    {
        var dir = OutDir();
        Directory.CreateDirectory(dir);
        frame.Save(Path.Combine(dir, $"{width}x{height}.{state}-{shown}.png"), PngBitmapEncoderOptions.Default);
    }
}
