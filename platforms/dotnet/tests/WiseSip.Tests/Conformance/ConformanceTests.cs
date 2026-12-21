using System.Diagnostics;
using Xunit;
using Xunit.Abstractions;

namespace WiseSip.Tests.Conformance;

public sealed class ConformanceTests(ITestOutputHelper output)
{
    private ScenarioRunner Runner() => new(TestServer.FromEnvironment(), output.WriteLine);

    /// <summary>The directories of the suite, in the order they are played: <c>scenarios/</c>, then <c>bridge/</c>.</summary>
    private static string[] ScenarioDirectories()
    {
        for (DirectoryInfo? dir = new(AppContext.BaseDirectory); dir is not null; dir = dir.Parent)
        {
            string candidate = Path.Combine(dir.FullName, "conformance", "scenarios");
            if (Directory.Exists(candidate)) return new[] { candidate, Path.Combine(dir.FullName, "conformance", "bridge") };
        }
        throw new DirectoryNotFoundException("conformance/scenarios was not found above " + AppContext.BaseDirectory);
    }

    private const string Both = """["testproxy", "pbx"]""";

    private static string Scenario(string servers, string steps) => $$"""{"name": "t", "servers": {{servers}}, "steps": [{{steps}}]}""";

    [Fact]
    public async Task Every_scenario_of_the_suite_passes_on_the_server_of_the_environment()
    {
        ScenarioRunner runner = Runner();
        IReadOnlyList<ScenarioOutcome> outcomes = await runner.RunDirectoriesAsync(ScenarioDirectories());

        Assert.Equal(15, outcomes.Count); // the thirteen scenarios of the first set and the two of bridge/
        string failed = string.Join("\n", outcomes.Where(o => o.Result == ScenarioResult.Fail).Select(o => $"{o.Name}: {o.Reason}"));
        Assert.True(ScenarioRunner.IsGood(outcomes), "a scenario failed, or none passed:\n" + failed);
        // The testproxy holds on all fifteen; the PBX skips the one scenario that does not list it.
        string expected = TestServer.FromEnvironment().Kind == "pbx" ? "pass=14 skip=1 fail=0" : "pass=15 skip=0 fail=0";
        Assert.Equal(expected, ScenarioRunner.Totals(outcomes));
    }

    [Fact]
    public async Task A_scenario_with_an_unknown_do_fails_naming_it_and_its_step_before_anything_is_played()
    {
        ScenarioOutcome outcome = await Runner().RunTextAsync("99-unknown", Scenario(Both,
            """{"do": "start", "phone": "a"}, {"do": "frobnicate", "phone": "a"}"""));

        Assert.Equal(ScenarioResult.Fail, outcome.Result);
        Assert.Contains("frobnicate", outcome.Reason);
        Assert.Contains("step 2", outcome.Reason);
    }

    [Fact]
    public async Task An_expect_that_cannot_come_true_fails_with_its_step_number_within_a_second()
    {
        ScenarioRunner runner = Runner();

        // No call, no phone: the expectation is the only step.
        var clock = Stopwatch.StartNew();
        ScenarioOutcome alone = await runner.RunTextAsync("98-impossible", Scenario(Both,
            """{"expect": "call", "phone": "a", "state": "incoming", "within_ms": 300}"""));
        TimeSpan took = clock.Elapsed;
        Assert.Equal(ScenarioResult.Fail, alone.Result);
        Assert.Contains("step 1", alone.Reason);
        Assert.Contains("within 300 ms", alone.Reason);
        Assert.True(took < TimeSpan.FromSeconds(1), $"the failure took {took.TotalMilliseconds:0} ms");

        // A phone that registers, and a call that never comes.
        ScenarioOutcome registered = await runner.RunTextAsync("98-impossible-later", Scenario(Both, """
            {"do": "start", "phone": "a"},
            {"expect": "registration", "phone": "a", "state": "registered"},
            {"expect": "call", "phone": "a", "state": "incoming", "within_ms": 300}
            """));
        Assert.Equal(ScenarioResult.Fail, registered.Result);
        Assert.Contains("step 3", registered.Reason);
        Assert.Contains("within 300 ms", registered.Reason);
    }

    private const string Decline = """
        {"do": "start", "phone": "a"}, {"do": "start", "phone": "b"},
        {"expect": "registration", "phone": "a", "state": "registered"},
        {"expect": "registration", "phone": "b", "state": "registered"},
        {"do": "dial", "phone": "a", "to": "b", "video": true},
        {"expect": "call", "phone": "b", "state": "incoming"},
        {"do": "decline", "phone": "b"},
        """;

    [Fact]
    public async Task An_end_object_picks_the_list_of_the_runs_kind_and_a_malformed_one_is_refused_before_anything_is_played()
    {
        ScenarioRunner runner = Runner();
        string kind = TestServer.FromEnvironment().Kind;
        string other = kind == "pbx" ? "testproxy" : "pbx";

        // The caller of a declined call ends declined on the test proxy and rejected on the PBX.
        const string right = """{"testproxy": ["declined"], "pbx": ["rejected"]}""";
        const string swapped = """{"testproxy": ["rejected"], "pbx": ["declined"]}""";
        string Ended(string end) => Scenario(Both, Decline + $$"""{"expect": "call", "phone": "a", "state": "ended", "end": {{end}}}""");

        ScenarioOutcome fits = await runner.RunTextAsync("97-right", Ended(right));
        Assert.True(fits.Result == ScenarioResult.Pass, fits.Reason);
        // An end that fits only the other kind's list fails, and says what the end was.
        ScenarioOutcome wrong = await runner.RunTextAsync("97-swapped", Ended(swapped));
        Assert.Equal(ScenarioResult.Fail, wrong.Result);
        Assert.Contains("step 8", wrong.Reason);
        Assert.Contains("end is ", wrong.Reason);

        // Malformed objects: refused with the step of the expect (step 2), so nothing of step 1 (a hold on a phone that was
        // never started, which fails when it is played) was played, whatever the run's kind and the scenario's servers.
        (string Servers, string End, string Wants)[] rows =
        {
            (Both, """{"testproxy": ["declined"]}""", "pbx"),
            ($"[\"{other}\"]", $"{{\"{kind}\": [\"declined\"]}}", other), // the scenario would be skipped on this server
            (Both, """{"testproxy": ["declined"], "pbx": ["rejected"], "asterisk": ["busy"]}""", "asterisk"),
            (Both, """{"testproxy": "declined", "pbx": ["rejected"]}""", "testproxy"),
            (Both, """{"testproxy": [1], "pbx": ["rejected"]}""", "testproxy"),
            (Both, """{"testproxy": ["nonsense"], "pbx": ["rejected"]}""", "nonsense"),
            (Both, """{"testproxy": ["declined"], "pbx": ["rejected"], "pbx": ["busy"]}""", "pbx twice"),
            (Both, "{}", "testproxy"),
            (Both, "\"busy\"", "end"),
        };
        foreach ((string servers, string end, string wants) in rows)
        {
            ScenarioOutcome refused = await runner.RunTextAsync("97-malformed", Scenario(servers,
                $$"""{"do": "hold", "phone": "a"}, {"expect": "call", "phone": "a", "state": "ended", "end": {{end}}}"""));
            Assert.True(refused.Result == ScenarioResult.Fail && refused.Reason.StartsWith("step 2: ") && refused.Reason.Contains(wants),
                $"servers {servers}, end {end}: wanted a refusal of step 2 naming \"{wants}\", got {refused.Result} \"{refused.Reason}\"");
        }
    }

    [Fact]
    public async Task A_scenario_the_format_does_not_allow_is_refused_naming_what_is_wrong()
    {
        ScenarioRunner runner = Runner();
        // (step, text its refusal holds; "" for a step that is good)
        (string Step, string Wants)[] rows =
        {
            ("""{"do": "wait", "ms": 1}""", ""),
            ("""{"do": "wait", "ms": 1, "error": "busy"}""", "unknown field \"error\""),
            ("""{"expect": "frobnicate", "phone": "a"}""", "unknown expect \"frobnicate\""),
            ("""{"do": "hold", "phone": "a", "colour": "red"}""", "unknown field \"colour\""),
            ("""{"do": "hold", "phone": "e"}""", "unknown phone \"e\""),
            ("""{"do": "hold"}""", "missing field \"phone\""),
            ("""{"do": "hold", "phone": "a", "error": "nope"}""", "unknown command error \"nope\""),
            ("""{"do": "dial", "phone": "a"}""", "one of \"to\" and \"target\""),
            ("""{"do": "dial", "phone": "a", "to": "b", "target": "1"}""", "one of \"to\" and \"target\""),
            ("""{"do": "hold", "expect": "call", "phone": "a"}""", "exactly one of"),
            ("""{"do": "wait", "ms": 1, "ms": 2}""", "unknown field \"ms\""), // a key given twice
            ("""{"do": "mute", "phone": "a"}""", "missing field \"on\""),
            ("""{"expect": "call", "phone": "a", "state": "ended", "end": "busy"}""", "end"),
            ("""{"expect": "call", "phone": "a", "state": "nowhere"}""", "unknown call state \"nowhere\""),
            // The numbers the reader of the Rust runner took (T18): a whole number of 0 or more is the only one that is good.
            ("""{"do": "wait", "ms": +1}""", "bad JSON"),
            ("""{"do": "wait", "ms": 01}""", "bad JSON"),
            ("""{"do": "wait", "ms": 1.}""", "bad JSON"),
            ("""{"do": "wait", "ms": .5}""", "bad JSON"),
            ("""{"do": "wait", "ms": 1e999}""", "\"ms\""),
            ("""{"do": "wait", "ms": 1.5}""", "\"ms\""),
            ("""{"do": "wait", "ms": -1}""", "\"ms\""),
            ("{\"do\": \"wait\", \"ms\": 1}\u0001", "bad JSON"), // a control character
            ("{\"do\": \"hold\", \"phone\": \"a\u0001\"}", "bad JSON"), // in a string
        };
        foreach ((string step, string wants) in rows)
        {
            ScenarioOutcome outcome = await runner.RunTextAsync("96-format", Scenario(Both, step));
            if (wants.Length == 0)
            {
                Assert.True(outcome.Result == ScenarioResult.Pass, $"{step}: wanted a good scenario, got {outcome.Result} {outcome.Reason}");
            }
            else
            {
                Assert.True(outcome.Result == ScenarioResult.Fail && outcome.Reason.Contains(wants),
                    $"{step}: wanted a refusal naming {wants}, got {outcome.Result} \"{outcome.Reason}\"");
            }
        }
        // Text after the value, and text that is no scenario at all.
        Assert.Contains("bad JSON", (await runner.RunTextAsync("96-trailing", Scenario(Both, "") + " x")).Reason);
        Assert.Contains("bad JSON", (await runner.RunTextAsync("96-comma", Scenario(Both, """{"do": "wait", "ms": 1},"""))).Reason);
    }

    [Fact]
    public void Goertzel_judges_a_tone_by_the_readmes_test_vector_at_8_and_48_kHz()
    {
        static short[] Sine(int hz, int rate, int ms) =>
            Enumerable.Range(0, rate * ms / 1000).Select(n => (short)Math.Round(8000 * Math.Sin(2 * Math.PI * hz * n / rate))).ToArray();

        foreach (int rate in new[] { 8000, 48000 })
        {
            short[] tone = Sine(600, rate, 400);
            Assert.InRange(ScenarioRunner.Goertzel.Power(tone, 600, rate), 1.5e7, 1.7e7);
            Assert.True(ScenarioRunner.Goertzel.Power(tone, 600, rate) > ScenarioRunner.Goertzel.TonePresent);
            Assert.True(ScenarioRunner.Goertzel.Power(tone, 800, rate) < ScenarioRunner.Goertzel.ToneAbsent, $"800 Hz at {rate}");
            Assert.True(ScenarioRunner.Goertzel.Power(new short[rate * 400 / 1000], 600, rate) < ScenarioRunner.Goertzel.ToneAbsent, "silence");
            Assert.True(ScenarioRunner.Goertzel.Power(Sine(800, rate, 400), 600, rate) < ScenarioRunner.Goertzel.ToneAbsent, "an 800 Hz tone at 600 Hz");
        }
        Assert.Equal(4.0e6, ScenarioRunner.Goertzel.TonePresent);
        Assert.Equal(4.0e5, ScenarioRunner.Goertzel.ToneAbsent);
    }

    [Fact]
    public void Bridge_steps_with_a_bad_shape_are_refused_naming_the_step_and_no_server_is_needed()
    {
        const string StartA = """{"do": "start", "phone": "a"}""";
        string Of(string steps) => Scenario(Both, steps);
        // (scenario, users configured, text the refusal holds; "" for a good scenario)
        (string Json, int Users, string Wants)[] rows =
        {
            (Of($$"""{"do": "bridge", "phones": ["a", "b"], "tone_hz": 1000}, {{StartA}}, {"do": "start", "phone": "c", "tone_hz": 600}, {"do": "merge", "phones": ["a", "b"], "error": "wrong_state"}, {"do": "split", "phone": "b", "error": "not_merged"}, {"do": "focus", "phone": "a"}, {"do": "bridge_hold", "phone": "a", "error": "merged"}, {"expect": "tone", "phone": "bridge", "hz": 800, "present": false, "window_ms": 500}, {"expect": "tone", "phone": "c", "hz": 800, "present": true}, {"expect": "leg", "phone": "a", "mode": "merged"}"""), 4, ""),
            (Of("""{"do": "merge", "phones": ["a", "b"], "colour": "red"}"""), 4, "step 1: unknown field \"colour\""),
            (Of("""{"do": "bridge", "phones": ["a"], "tone_hz": 1000, "colour": "red"}"""), 4, "step 1: unknown field \"colour\""),
            (Of("""{"do": "start", "phone": "e"}"""), 4, "step 1: unknown phone \"e\""),
            (Of("""{"do": "merge", "phones": ["a", "e"]}"""), 4, "step 1: unknown phone \"e\""),
            (Of("""{"do": "merge", "phones": ["a", "a"]}"""), 4, "step 1: \"phones\" names phone a twice"),
            (Of("""{"do": "merge", "phones": []}"""), 4, "step 1: \"phones\" is empty"),
            (Of("""{"do": "start", "phone": "a", "tone_hz": 4000}"""), 4, "step 1: field \"tone_hz\" is not between 1 and 3999"),
            (Of("""{"do": "start", "phone": "a", "tone_hz": 0}"""), 4, "step 1: field \"tone_hz\" is not between 1 and 3999"),
            (Of("""{"expect": "tone", "phone": "c", "present": true}"""), 4, "step 1: missing field \"hz\""),
            (Of("""{"expect": "tone", "phone": "c", "hz": 600}"""), 4, "step 1: missing field \"present\""),
            (Of("""{"expect": "tone", "phone": "c", "hz": 600, "present": true, "window_ms": 100}"""), 4, "step 1: field \"window_ms\" is 100"),
            (Of("""{"expect": "tone", "phone": "c", "hz": 600, "present": true, "window_ms": 5001}"""), 4, "step 1: field \"window_ms\" is 5001"),
            (Of("""{"expect": "leg", "phone": "a", "mode": "frobnicated"}"""), 4, "step 1: unknown leg mode \"frobnicated\""),
            (Of("""{"expect": "leg", "phone": "bridge", "mode": "idle"}"""), 4, "step 1: unknown phone \"bridge\""),
            (Of("""{"do": "split", "phone": "b", "error": "frobnicated"}"""), 4, "step 1: unknown command error \"frobnicated\""),
            (Of($$"""{{StartA}}, {"do": "bridge", "phones": ["a", "b"], "tone_hz": 1000}"""), 4, "step 2: bridge names phone a after its start"),
            (Of("""{"do": "bridge", "phones": ["a"]}, {"do": "bridge", "phones": ["b"]}"""), 4, "step 2: a scenario has one bridge"),
            (Of($$"""{{StartA}}, {"do": "start", "phone": "c"}"""), 2, "setup: step 2: phone c has no user"),
            (Of("""{"do": "dial", "phone": "a", "to": "d"}"""), 3, "setup: step 1: phone d has no user"),
        };
        foreach ((string json, int users, string wants) in rows)
        {
            string? refusal = ScenarioRunner.Refusal(json, users);
            Assert.True(wants.Length == 0 ? refusal is null : refusal is not null && refusal.Contains(wants),
                $"{json}\nwanted: \"{wants}\"\ngot: \"{refusal}\"");
        }
    }

    [Fact]
    public async Task A_scenario_that_names_a_phone_without_a_user_fails_as_a_setup_error_before_anything_is_played()
    {
        TestServer two = TestServer.FromEnvironment() with { Users = TestServer.FromEnvironment().Users.Take(2).ToList() };
        ScenarioOutcome outcome = await new ScenarioRunner(two, _ => { }).RunTextAsync("95-setup", Scenario(Both,
            """{"do": "start", "phone": "a"}, {"do": "start", "phone": "c"}"""));

        Assert.Equal(ScenarioResult.Fail, outcome.Result);
        Assert.StartsWith("setup: step 2: phone c has no user", outcome.Reason);
    }

    [Fact]
    public void A_server_kind_other_than_testproxy_or_pbx_is_an_error_and_a_run_that_passes_nothing_fails()
    {
        TestServer bogus = TestServer.FromEnvironment() with { Kind = "bogus" };
        var error = Assert.Throws<ArgumentException>(() => new ScenarioRunner(bogus, _ => { }));
        Assert.Contains("bogus", error.Message);
        Assert.Throws<ArgumentException>(() => new ScenarioRunner(bogus with { Kind = "" }, _ => { }));

        // Two to four users: one or five make the run fail before anything is played.
        TestServer good = TestServer.FromEnvironment();
        var users = Enumerable.Range(1, 5).Select(n => ($"200{n}", "x")).ToList();
        Assert.Throws<ArgumentException>(() => new ScenarioRunner(good with { Users = users.Take(1).ToList() }, _ => { }));
        Assert.Throws<ArgumentException>(() => new ScenarioRunner(good with { Users = users }, _ => { }));
        _ = new ScenarioRunner(good with { Users = users.Take(4).ToList() }, _ => { });

        var pass = new ScenarioOutcome("p", ScenarioResult.Pass);
        var skip = new ScenarioOutcome("s", ScenarioResult.Skip);
        var fail = new ScenarioOutcome("f", ScenarioResult.Fail);
        Assert.True(ScenarioRunner.IsGood(new[] { pass, skip }));
        Assert.False(ScenarioRunner.IsGood(new[] { skip }));
        Assert.False(ScenarioRunner.IsGood(new[] { pass, fail }));
        Assert.False(ScenarioRunner.IsGood(Array.Empty<ScenarioOutcome>()));
    }
}
