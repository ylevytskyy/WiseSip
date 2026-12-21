using Avalonia.Controls;
using Avalonia.Data;
using Avalonia.Headless.XUnit;
using Demo.Core.Kit;
using Demo.Core.L10n;
using Demo.Design;
using Demo.Tests.Look;
using Xunit;

namespace Demo.Tests.Design;

public class LocTests
{
    private static TextBlock Bound(string key, params BindingBase[] args)
    {
        var extension = new TExtension(key);
        if (args.Length > 0) extension.Arg0 = args[0];
        if (args.Length > 1) extension.Arg1 = args[1];
        var text = new TextBlock();
        text.Bind(TextBlock.TextProperty, (BindingBase)extension.ProvideValue(null!));
        return text;
    }

    [AvaloniaFact(DisplayName = "a {loc:T menuHold} text changes with the language without being recreated")]
    public void TextFollowsTheLanguage()
    {
        using var window = LookHarness.Open("idle");
        var text = Bound("menuHold");
        Assert.Equal("Hold", text.Text);
        window.Launch.SetLanguage(LanguageChoice.Uk);
        Assert.Equal("Утримати", text.Text);
        window.Launch.SetLanguage(LanguageChoice.Pl);
        Assert.Equal("Wstrzymaj", text.Text);
        window.Launch.SetLanguage(LanguageChoice.En);
        Assert.Equal("Hold", text.Text);
    }

    [AvaloniaFact(DisplayName = "a {loc:T accountRegisteredStatus} text takes its arguments from bindings and follows the language")]
    public void TextWithArguments()
    {
        using var window = LookHarness.Open("idle");
        var source = new { Time = "07:05", Minutes = 3 };
        var text = Bound("accountRegisteredStatus", new Binding("Time") { Source = source }, new Binding("Minutes") { Source = source });
        Assert.Equal("Registered at 07:05 for 3 min", text.Text);
        window.Launch.SetLanguage(LanguageChoice.Uk);
        Assert.Equal("Зареєстровано о 07:05 на 3 хв", text.Text);
    }

    [AvaloniaFact(DisplayName = "the launch's language sets the localizer")]
    public void LaunchLanguageSetsStrings()
    {
        using (LookHarness.OpenArgs(Shell.ShellTests.With(LookStates.Args("idle"), "lang=uk")))
            Assert.Equal(Language.Uk, Strings.GetLanguage());
        using (LookHarness.OpenArgs(Shell.ShellTests.With(LookStates.Args("idle"), "lang=pl")))
            Assert.Equal(Language.Pl, Strings.GetLanguage());
        using (LookHarness.Open("idle"))
            Assert.Equal(Language.En, Strings.GetLanguage());
    }
}
