using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Demo.Core.L10n;
using Demo.Tests.Look;
using Demo.Tests.Sidebar;
using Xunit;

namespace Demo.Tests.Editor;

// AccountEditor.tsx:256,344: the form takes no pointer while the profile cannot be saved (an ephemeral launch, or a profile with a call).
public class EditorLockTests
{
    private static LookWindow Open(params string[] tokens) => LookHarness.OpenArgs([.. tokens, "editor=1", "theme=dark", "lang=en", "capture=flat"]);

    private static TextBox UserBox(LookWindow w) => Assert.IsType<TextBox>(AccountEditorTests.Named(AccountEditorTests.Sheet(w), Strings.T("accountEditorFieldUser")));

    private static string ClickAndType(LookWindow w, string text)
    {
        var box = UserBox(w);
        SidebarTests.Click(w, box);
        w.Window.KeyTextInput(text);
        w.Pump();
        return box.Text ?? "";
    }

    [AvaloniaFact(DisplayName = "a form that can be saved takes a click and typing")]
    public void ASaveableFormIsEditable()
    {
        using var w = Open("profiles=" + LookStates.EditorProfiles);
        var before = UserBox(w).Text;
        Assert.DoesNotContain(Strings.T("accountEditorEphemeralNotice"), AccountEditorTests.Texts(AccountEditorTests.Sheet(w)));
        Assert.NotEqual(before, ClickAndType(w, "9"));
    }

    [AvaloniaFact(DisplayName = "a form that cannot be saved (an ephemeral launch) takes no click")]
    public void AnUnsaveableFormIsNotEditable()
    {
        using var w = Open("accounts=1001:test1001", "clock=" + LookStates.Clock, "script=wait=3");
        Assert.Contains(Strings.T("accountEditorEphemeralNotice"), AccountEditorTests.Texts(AccountEditorTests.Sheet(w)));
        var before = UserBox(w).Text;
        Assert.Equal(before, ClickAndType(w, "9"));
    }
}
