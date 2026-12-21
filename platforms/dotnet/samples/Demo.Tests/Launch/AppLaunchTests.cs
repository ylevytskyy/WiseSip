using Avalonia.Headless.XUnit;
using Demo.Core;
using Demo.Core.Design;
using Demo.Core.Kit;
using Demo.Core.L10n;
using Demo.Core.View;
using Demo.Launch;
using Demo.Tests.Look;
using Xunit;

namespace Demo.Tests.Launch;

/// <summary>The launch seam: command-line tokens to a running model, its theme and language, and the twelve look states reached through it.</summary>
public class AppLaunchTests
{
    private sealed class GatedStorage : MemoryStorage
    {
        public TaskCompletionSource Gate { get; } = new();

        public override async Task<string?> GetItem(string key)
        {
            await Gate.Task;
            return await base.GetItem(key);
        }
    }

    private static ViewState State(LookWindow w) => w.Launch.Observer.State;

    // describe: the twelve look states

    [AvaloniaTheory(DisplayName = "Given each of the 12 states, when opened, then Launch.Done is true and the window says the script is done")]
    [MemberData(nameof(StateNames))]
    public void Every_state_opens_and_is_done(string name)
    {
        using var w = LookHarness.Open(name);
        Assert.True(w.Launch.Done);
        Assert.True(w.Launch.ScriptDone);
        Assert.Equal("done", w.Window.ScriptState);
    }

    public static TheoryData<string> StateNames()
    {
        var data = new TheoryData<string>();
        foreach (var name in LookStates.Names) data.Add(name);
        return data;
    }

    [AvaloniaFact(DisplayName = "idle: registered, three log entries timed 07:05:13")]
    public void Idle_state()
    {
        using var w = LookHarness.Open("idle");
        var s = State(w);
        Assert.True(s.IsRegistered);
        Assert.Equal(
            ["WiseSipDemo started", "registering 1001@127.0.0.1:5070 over UDP", "1001: registered, expires in 3599 s"],
            s.Log.Select(e => e.Text).ToArray());
        Assert.All(s.Log, e => Assert.Equal("07:05:13", e.Time));
        Assert.Empty(s.Call.Rows);
    }

    [AvaloniaFact(DisplayName = "audio-call: one active audio row to 1003 at 4 s")]
    public void Audio_call_state()
    {
        using var w = LookHarness.Open("audio-call");
        var row = Assert.Single(State(w).Call.Rows);
        Assert.Contains("1003", row.Peer);
        Assert.Equal(CallPhase.Active, row.Phase);
        Assert.Equal(4, row.ElapsedSeconds);
        Assert.False(row.Video);
    }

    [AvaloniaFact(DisplayName = "video-call: one active video row to 1003 at 4 s")]
    public void Video_call_state()
    {
        using var w = LookHarness.Open("video-call");
        var row = Assert.Single(State(w).Call.Rows);
        Assert.Contains("1003", row.Peer);
        Assert.Equal(CallPhase.Active, row.Phase);
        Assert.Equal(4, row.ElapsedSeconds);
        Assert.True(row.Video);
    }

    [AvaloniaFact(DisplayName = "hold: the video row is held")]
    public void Hold_state()
    {
        using var w = LookHarness.Open("hold");
        var row = Assert.Single(State(w).Call.Rows);
        Assert.Contains("1003", row.Peer);
        Assert.Equal(CallMode.Held, row.Mode);
        Assert.True(row.Video);
    }

    [AvaloniaFact(DisplayName = "incoming: one row in phase Incoming from 1003")]
    public void Incoming_state()
    {
        using var w = LookHarness.Open("incoming");
        var row = Assert.Single(State(w).Call.Rows);
        Assert.Equal(CallPhase.Incoming, row.Phase);
        Assert.Equal(Direction.Incoming, row.Direction);
        Assert.Contains("1003", row.Peer);
    }

    [AvaloniaFact(DisplayName = "accounts-main: two accounts")]
    public void Accounts_main_state()
    {
        using var w = LookHarness.Open("accounts-main");
        Assert.Equal(["1001", "1003"], State(w).Accounts.Select(a => a.User).ToArray());
    }

    [AvaloniaFact(DisplayName = "two-calls: two tiles")]
    public void Two_calls_state()
    {
        using var w = LookHarness.Open("two-calls");
        Assert.Equal(2, State(w).Call.Tiles.Count);
    }

    [AvaloniaFact(DisplayName = "merged: four rows")]
    public void Merged_state()
    {
        using var w = LookHarness.Open("merged");
        Assert.Equal(4, State(w).Call.Rows.Count);
    }

    [AvaloniaTheory(DisplayName = "the editor states: the account editor is open with 3 profiles")]
    [InlineData("accounts-editor-en")]
    [InlineData("accounts-editor-uk")]
    public void Editor_states(string name)
    {
        using var w = LookHarness.Open(name);
        var editor = State(w).AccountEditor;
        Assert.NotNull(editor);
        Assert.Equal(["Alice (1171)", "Bob (1172)", "Spare (1173)"], editor.Profiles.Select(p => p.Label).ToArray());
    }

    [AvaloniaFact(DisplayName = "idle-light is the light theme in English, idle-uk the dark theme in Ukrainian")]
    public void Theme_and_language_states()
    {
        using (var light = LookHarness.Open("idle-light"))
        {
            Assert.Equal(ThemeMode.Light, light.Launch.Theme);
            Assert.Equal(Language.En, light.Launch.Language);
            Assert.True(light.Launch.Flat);
        }
        using var uk = LookHarness.Open("idle-uk");
        Assert.Equal(ThemeMode.Dark, uk.Launch.Theme);
        Assert.Equal(Language.Uk, uk.Launch.Language);
    }

    // describe: the launch

    [AvaloniaFact(DisplayName = "with no query the app starts offline with no account (interaction.spec.ts:31)")]
    public void No_arguments()
    {
        using var w = LookHarness.OpenArgs([]);
        var s = State(w);
        Assert.False(s.IsRegistered);
        Assert.Empty(s.Accounts);
        Assert.False(s.SignIn.Busy);
        Assert.Contains(s.Log, e => e.Text == "WiseSipDemo started");
    }

    [AvaloniaFact(DisplayName = "Done stays false until the settings storage opens although the script is done (App.tsx:84-87)")]
    public void Done_waits_for_settings()
    {
        var storage = new GatedStorage();
        using var w = LookHarness.OpenArgs(LookStates.Args("idle"), storage: storage, waitDone: false);
        w.Pump();
        Assert.True(w.Launch.ScriptDone);
        Assert.False(w.Launch.Done);
        Assert.Equal("running", w.Window.ScriptState);
        storage.Gate.SetResult();
        w.WaitDone();
        Assert.True(w.Launch.Done);
        Assert.Equal("done", w.Window.ScriptState);
    }

    [AvaloniaFact(DisplayName = "a theme or language in the address wins over the kept one until the menu changes it (menu.spec.ts:110)")]
    public void Address_wins_until_changed()
    {
        ThemeMode? system = ThemeMode.Dark;
        using var w = LookHarness.OpenArgs(["theme=light", "lang=uk"], systemTheme: () => system, systemLanguages: ["pl-PL"]);
        Assert.Equal(ThemeMode.Light, w.Launch.Theme);
        Assert.Equal(Language.Uk, w.Launch.Language);
        var changed = new List<string?>();
        w.Launch.PropertyChanged += (_, e) => changed.Add(e.PropertyName);

        w.Launch.SetTheme(ThemeChoice.System);
        Assert.Equal(ThemeMode.Dark, w.Launch.Theme);
        Assert.Equal(Language.Uk, w.Launch.Language); // the language axis is still the address's
        w.Launch.SetLanguage(LanguageChoice.System);
        Assert.Equal(Language.Pl, w.Launch.Language);
        Assert.Contains(nameof(AppLaunch.Theme), changed);
        Assert.Contains(nameof(AppLaunch.Language), changed);

        w.Launch.SetTheme(ThemeChoice.Light);
        Assert.Equal(ThemeMode.Light, w.Launch.Theme);
        Assert.Equal(ThemeChoice.Light, w.Launch.ThemeChoice);
        w.Launch.SetLanguage(LanguageChoice.En);
        Assert.Equal(Language.En, w.Launch.Language);
        Assert.Equal(LanguageChoice.En, w.Launch.LanguageChoice);
    }

    [AvaloniaFact(DisplayName = "the kept choice applies when the address names none")]
    public void Kept_choice_applies()
    {
        var storage = new MemoryStorage();
        storage.SetItem("themeMode", "light").GetAwaiter().GetResult();
        storage.SetItem("appLanguage", "pl").GetAwaiter().GetResult();
        using var w = LookHarness.OpenArgs([], storage: storage);
        Assert.Equal(ThemeMode.Light, w.Launch.Theme);
        Assert.Equal(Language.Pl, w.Launch.Language);
    }

    [AvaloniaFact(DisplayName = "script=wait=1 without a clock is done after about one real second")]
    public void Real_time_script()
    {
        var watch = System.Diagnostics.Stopwatch.StartNew();
        using var w = LookHarness.OpenArgs(["script=wait=1"], waitDone: false);
        w.Pump();
        Assert.False(w.Launch.Done);
        w.WaitDone();
        watch.Stop();
        Assert.InRange(watch.Elapsed.TotalSeconds, 0.9, 3.0);
        Assert.True(w.Launch.ScriptDone);
    }

    // describe: JsonFileStorage

    private static string TempFile() => Path.Combine(Directory.CreateTempSubdirectory("wisesip-json-storage").FullName, "settings.json");

    [Fact(DisplayName = "JsonFileStorage keeps a value across instances")]
    public async Task Json_round_trip()
    {
        var path = TempFile();
        await new JsonFileStorage(path).SetItem("themeMode", "light");
        await new JsonFileStorage(path).SetItem("appLanguage", "uk");
        var again = new JsonFileStorage(path);
        Assert.Equal("light", await again.GetItem("themeMode"));
        Assert.Equal("uk", await again.GetItem("appLanguage"));
        await again.RemoveItem("themeMode");
        Assert.Null(await new JsonFileStorage(path).GetItem("themeMode"));
        Assert.Equal("uk", await new JsonFileStorage(path).GetItem("appLanguage"));
    }

    [Fact(DisplayName = "JsonFileStorage reads a missing file as empty and does not create it")]
    public async Task Json_missing_file()
    {
        var path = TempFile();
        Assert.Null(await new JsonFileStorage(path).GetItem("themeMode"));
        Assert.False(File.Exists(path));
    }

    [Fact(DisplayName = "JsonFileStorage reads a corrupt file as empty and a later write repairs it")]
    public async Task Json_corrupt_file()
    {
        var path = TempFile();
        await File.WriteAllTextAsync(path, "{ not json", TestContext.Current.CancellationToken);
        var storage = new JsonFileStorage(path);
        Assert.Null(await storage.GetItem("themeMode"));
        await storage.SetItem("themeMode", "dark");
        Assert.Equal("dark", await new JsonFileStorage(path).GetItem("themeMode"));
    }

    [Fact(DisplayName = "JsonFileStorage replaces the file atomically and leaves no temporary file")]
    public async Task Json_atomic_replace()
    {
        var path = TempFile();
        var storage = new JsonFileStorage(path);
        await storage.SetItem("themeMode", "light");
        await storage.SetItem("themeMode", "dark");
        Assert.Equal([path], Directory.GetFiles(Path.GetDirectoryName(path)!));
        Assert.Equal("dark", await new JsonFileStorage(path).GetItem("themeMode"));
    }

    [Fact(DisplayName = "AppSettings over JsonFileStorage writes only themeMode and appLanguage")]
    public async Task Json_holds_appearance_keys_only()
    {
        var path = TempFile();
        var settings = await AppSettings.Open(new JsonFileStorage(path));
        await settings.SetTheme(ThemeChoice.Light);
        await settings.SetLanguage(LanguageChoice.Pl);
        var keys = System.Text.Json.JsonDocument.Parse(await File.ReadAllTextAsync(path, TestContext.Current.CancellationToken)).RootElement.EnumerateObject().Select(p => p.Name).Order().ToArray();
        Assert.Equal(["appLanguage", "themeMode"], keys);
        var reopened = await AppSettings.Open(new JsonFileStorage(path));
        Assert.Equal((ThemeChoice.Light, LanguageChoice.Pl), (reopened.Theme, reopened.Language));
    }

    [Fact(DisplayName = "the default JsonFileStorage lives in ApplicationData/WiseSipDemo/settings.json")]
    public void Json_default_path()
    {
        var expected = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "WiseSipDemo", "settings.json");
        Assert.Equal(expected, new JsonFileStorage().Path);
    }
}
