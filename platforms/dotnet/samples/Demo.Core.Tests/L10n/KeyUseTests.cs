using System.Diagnostics;
using System.Text.RegularExpressions;
using Demo.Core.Kit;
using Demo.Core.L10n;
using Demo.Core.Model;
using Demo.Core.Tests.Support;
using Demo.Core.View;
using Xunit;

namespace Demo.Core.Tests.L10n;

// The L10nKey check: keys are plain strings in Core, so this keeps every key that code or XAML names inside en.
public class KeyUseTests
{
    internal static string SamplesDir()
    {
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        while (dir is not null && !File.Exists(Path.Combine(dir.FullName, "Demo.sln"))) dir = dir.Parent;
        return dir?.FullName ?? throw new InvalidOperationException("Demo.sln not found above " + AppContext.BaseDirectory);
    }

    [Fact(DisplayName = "GeneratedStringsAreCurrent")]
    public async Task GeneratedStringsAreCurrent()
    {
        var samples = SamplesDir();
        ProcessStartInfo info = new("node") { WorkingDirectory = samples, RedirectStandardOutput = true, RedirectStandardError = true };
        info.ArgumentList.Add(Path.Combine(samples, "tools", "gen-strings.mjs"));
        info.ArgumentList.Add("--check");
        Process process;
        try { process = Process.Start(info)!; }
        catch (System.ComponentModel.Win32Exception e) { throw new Xunit.Sdk.XunitException("node is required to check Strings.g.cs and was not found: " + e.Message); }
        var token = TestContext.Current.CancellationToken;
        var output = process.StandardOutput.ReadToEndAsync(token);
        var errors = process.StandardError.ReadToEndAsync(token);
        await process.WaitForExitAsync(token);
        Assert.True(process.ExitCode == 0, "Strings.g.cs is stale or the generator failed (run node tools/gen-strings.mjs):\n" + await output + await errors);
    }

    private static IEnumerable<string> Files(string root, string pattern) =>
        Directory.EnumerateFiles(root, pattern, SearchOption.AllDirectories)
            .Where(f => !f.Contains(Path.DirectorySeparatorChar + "obj" + Path.DirectorySeparatorChar) && !f.Contains(Path.DirectorySeparatorChar + "bin" + Path.DirectorySeparatorChar));

    private static IEnumerable<(string Key, string Where)> Literals(string root, string pattern, Regex regex) =>
        Files(root, pattern).SelectMany(f => regex.Matches(File.ReadAllText(f)).Select(m => (m.Groups[1].Value, Path.GetRelativePath(root, f))));

    private static void AssertAllInEn(IEnumerable<(string Key, string Where)> uses, int atLeast)
    {
        var list = uses.ToList();
        Assert.True(list.Count >= atLeast, $"expected at least {atLeast} key uses, found {list.Count}");
        var missing = list.Where(u => !Strings.Has(u.Key)).Select(u => $"{u.Key} ({u.Where})").Distinct().ToList();
        Assert.True(missing.Count == 0, "keys missing from en: " + string.Join(", ", missing));
    }

    [Fact(DisplayName = "every key of the command titles exists in en")]
    public async Task CommandTitles()
    {
        const string one = "?accounts=1001:test1001&clock=2026-01-01T07:05:13";
        var searches = new[]
        {
            "",
            one + "&script=wait=3,call=1003,wait=1",
            one + "&script=wait=3,call=1003,wait-calls=1,wait=4",
            one + "&script=wait=3,call=1003,wait-calls=1,wait=4,hold,wait=2",
            "?accounts=1001:test1001,1003:test1003&clock=2026-01-01T07:05:13&script=wait=3,call-from=1001:1005,call-from=1003:1005,wait-calls=2,wait=2",
        };
        var titles = new List<(string, string)>();
        foreach (var search in searches)
        {
            var app = await Web.StartWebApp(search);
            await app.ScriptDone;
            foreach (var c in Commands.CommandsFor(ViewStateMapper.ToViewState(app.Model))) titles.Add((c.Title, "Commands.CommandsFor"));
        }
        foreach (var (muted, title) in new[] { (true, "menuUnmute"), (false, "menuMute") }) titles.Add((title, "Commands " + muted));
        AssertAllInEn(titles, 50);
    }

    [Fact(DisplayName = "every key of a toast in Demo.Core exists in en")]
    public void ToastKeys() =>
        AssertAllInEn(
            Literals(Path.Combine(SamplesDir(), "Demo.Core"), "*.cs", new Regex(@"(?:new ToastView\(|\bShow\()\s*""([^""]+)""")),
            1);

    [Fact(DisplayName = "every Strings.T literal in Demo and Demo.Core exists in en")]
    public void StringsTCalls()
    {
        var regex = new Regex(@"Strings\.T\(\s*""([^""]+)""");
        var uses = new[] { "Demo", "Demo.Core" }.SelectMany(p => Literals(Path.Combine(SamplesDir(), p), "*.cs", regex)).ToList();
        AssertAllInEn(uses, 0);
    }

    [Fact(DisplayName = "every {loc:T Key} in the Demo XAML exists in en")]
    public void XamlKeys() =>
        AssertAllInEn(Literals(Path.Combine(SamplesDir(), "Demo"), "*.axaml", new Regex(@"\{loc:T\s+(?:Key=)?([A-Za-z0-9_]+)")), 0);

    [Fact(DisplayName = "the key scan notices a key that en does not have")]
    public void ScanNoticesBadKey()
    {
        var bad = Assert.ThrowsAny<Exception>(() => AssertAllInEn([("noSuchKey", "scratch")], 1));
        Assert.Contains("noSuchKey", bad.Message);
    }
}
