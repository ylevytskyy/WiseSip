package org.wisesip.conformance

import java.io.File
import java.nio.file.Files
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.wisesip.Endpoint
import org.wisesip.TestServer
import org.wisesip.parseUsers

/**
 * The Kotlin runner of the conformance suite (`conformance/README.md`): it plays the scenarios
 * of `conformance/scenarios/` through the public API on the server the environment names, and
 * prints the `CONFORMANCE` lines that `scripts/sdk-stages/android-jvm.sh` reads.
 */
class ConformanceTest {
    private val scenarios = File(System.getProperty("wisesip.repo.root") ?: error("wisesip.repo.root"), "conformance/scenarios")

    private val bridgeScenarios = File(System.getProperty("wisesip.repo.root") ?: error("wisesip.repo.root"), "conformance/bridge")

    private val messageScenarios = File(System.getProperty("wisesip.repo.root") ?: error("wisesip.repo.root"), "conformance/messages")

    private fun runner() = ScenarioRunner(TestServer.endpoint)

    /** Plays the given scenario files (name to text) from a directory of their own. */
    private fun play(vararg files: Pair<String, String>): List<Pair<String, Outcome>> {
        val dir = Files.createTempDirectory("wisesip-conformance").toFile()
        try {
            for ((name, text) in files) File(dir, name).writeText(text)
            return runner().runDir(dir)
        } finally {
            dir.deleteRecursively()
        }
    }

    private fun failure(outcome: Outcome): String =
        (outcome as? Outcome.Fail)?.why ?: throw AssertionError("not reported FAIL: $outcome")

    @Test
    fun everyScenarioPassesOnTheServerOfTheEnvironment() {
        val results = runner().runDir(scenarios) + runner().runDir(bridgeScenarios) + runner().runDir(messageScenarios)
        assertEquals("the thirteen scenarios of the first set, the two of the Bridge and the two of messages", 17, results.size)
        report(results)
        assertTrue(
            "a scenario failed, or none passed: " + results.filter { it.second is Outcome.Fail },
            runIsGood(results.map { it.second }),
        )
    }

    @Test
    fun aScenarioWithAnUnknownDoFailsNamingIt() {
        val results = play(
            "99-unknown.json" to
                """{"name": "unknown", "servers": ["testproxy", "pbx"], "steps": [{"do": "frobnicate", "phone": "a"}]}""",
        )
        val why = failure(results.single().second)
        assertTrue(why, why.contains("frobnicate"))
        assertTrue(why, why.contains("step 1"))
    }

    @Test
    fun anExpectThatCannotComeTrueFailsWithItsStepNumberWithinASecond() {
        val started = System.nanoTime()
        val results = play(
            "98-impossible.json" to
                """{"name": "impossible", "servers": ["testproxy", "pbx"], "steps": [
                    {"do": "wait", "ms": 1},
                    {"expect": "call", "phone": "a", "state": "incoming", "within_ms": 300}]}""",
        )
        val elapsedMs = (System.nanoTime() - started) / 1_000_000
        val why = failure(results.single().second)
        assertTrue(why, why.contains("step 2"))
        assertTrue("took $elapsedMs ms", elapsedMs < 1000)
    }

    @Test
    fun anEndObjectGivesEachKindItsOwnListAndAMalformedOneIsRefusedOnEveryKind() {
        val both = """["testproxy", "pbx"]"""
        fun scenario(servers: String, end: String) =
            """{"name": "t", "servers": $servers, "steps": [{"expect": "call", "phone": "a", "state": "ended", "end": $end}]}"""

        // The lists of a plain end and of an end object, by the kind of server.
        val declined = org.wisesip.CallEndKind.Declined
        val rejected = org.wisesip.CallEndKind.Rejected
        val perKind = parseScenario(scenario(both, """{"testproxy": ["declined"], "pbx": ["rejected"]}"""))
        val plain = parseScenario(scenario(both, """["declined", "rejected"]"""))
        assertEquals(listOf(declined), perKind.endsOf(1, "testproxy"))
        assertEquals(listOf(rejected), perKind.endsOf(1, "pbx"))
        assertEquals(listOf(declined, rejected), plain.endsOf(1, "testproxy"))
        assertEquals(listOf(declined, rejected), plain.endsOf(1, "pbx"))

        // A real call: scenario 06 with the lists swapped ends in the other kind's end, so it fails here.
        val original = File(scenarios, "06-decline.json").readText()
        val given = """{"testproxy": ["declined"], "pbx": ["rejected"]}"""
        assertTrue("scenario 06 no longer has the end object", original.contains(given))
        val swapped = original.replace(given, """{"testproxy": ["rejected"], "pbx": ["declined"]}""")
        val why = failure(play("06-decline.json" to swapped).single().second)
        assertTrue(why, why.contains("end is"))

        // Refused as FAIL before anything is played, also when the servers skip the run's kind.
        val other = if (TestServer.kind == "pbx") "testproxy" else "pbx"
        val rows = listOf(
            Triple(both, """{"testproxy": ["declined"]}""", "pbx"),
            Triple("""["pbx"]""", """{"testproxy": ["declined"]}""", "pbx"),
            Triple(both, """{"testproxy": ["declined"], "pbx": ["rejected"], "asterisk": ["busy"]}""", "asterisk"),
            Triple(both, """{"testproxy": "declined", "pbx": ["rejected"]}""", "testproxy"),
            Triple(both, """{"testproxy": [1], "pbx": ["rejected"]}""", "testproxy"),
            Triple(both, """{"testproxy": ["nonsense"], "pbx": ["rejected"]}""", "nonsense"),
            Triple(both, """{"testproxy": ["declined"], "pbx": ["rejected"], "pbx": ["busy"]}""", "twice"),
            Triple(both, "{}", "testproxy"),
            Triple("""["$other"]""", """{"asterisk": ["busy"], "$other": ["busy"]}""", "asterisk"),
        )
        for ((servers, end, wants) in rows) {
            val text = scenario(servers, end)
            val reason = failure(play("97-bad-end.json" to text).single().second)
            assertTrue("$text\nwanted \"$wants\", got: $reason", reason.contains(wants) && reason.contains("step 1"))
        }
    }

    @Test
    fun aServerKindOtherThanTestproxyOrPbxIsAnErrorAndARunThatPassesNothingFails() {
        assertEquals("testproxy", serverKind("testproxy"))
        assertEquals("pbx", serverKind("pbx"))
        for (bad in listOf("bogus", "", null)) assertThrows(IllegalArgumentException::class.java) { serverKind(bad) }
        assertTrue(runIsGood(listOf(Outcome.Pass, Outcome.Skip(""))))
        assertFalse(runIsGood(listOf(Outcome.Skip(""))))
        assertFalse(runIsGood(listOf(Outcome.Pass, Outcome.Fail(""))))
        assertFalse(runIsGood(emptyList()))
        assertNotEquals(Outcome.Pass, Outcome.Skip(""))
    }

    @Test
    fun theToneJudgementFollowsTheReadmeAtEveryRate() {
        fun sine(hz: Int, rate: Int, ms: Int) =
            ShortArray(rate * ms / 1000) { n -> Math.round(8000 * Math.sin(2 * Math.PI * hz * n / rate)).toShort() }
        // The README's vector: 400 ms of 600 Hz at 8 kHz.
        val vector = sine(600, 8000, 400)
        assertEquals(1.6e7, goertzel(vector, 600, 8000), 1e6)
        assertTrue(goertzel(vector, 800, 8000) < 1e5)
        // The delivered rate of this SDK is 48 kHz, with the same thresholds.
        val tone = sine(600, 48000, 400)
        assertTrue(goertzel(tone, 600, 48000) > TONE_PRESENT)
        assertTrue(goertzel(ShortArray(19200), 600, 48000) < TONE_ABSENT)
        assertTrue(goertzel(tone, 800, 48000) < TONE_ABSENT)
    }

    @Test
    fun aBadShapeOfTheBridgeFormatFailsNamingItsStep() {
        fun scenario(steps: String) = """{"name": "t", "servers": ["testproxy", "pbx"], "steps": [$steps]}"""
        // steps, the step number the reason names, and a word it holds
        val rows = listOf(
            Triple("""{"do": "merge", "phones": ["a", "b"], "bogus": 1}""", 1, "bogus"),
            Triple("""{"do": "wait", "ms": 1}, {"do": "start", "phone": "e"}""", 2, "\"e\""),
            Triple("""{"expect": "tone", "phone": "c", "present": true}""", 1, "hz"),
            Triple("""{"do": "start", "phone": "a"}, {"do": "bridge", "phones": ["a", "b"]}""", 2, "bridge"),
            Triple("""{"do": "bridge", "phones": ["a"]}, {"do": "bridge", "phones": ["b"]}""", 2, "bridge"),
            Triple("""{"expect": "tone", "phone": "c", "hz": 600, "present": true, "window_ms": 100}""", 1, "window_ms"),
            Triple("""{"expect": "leg", "phone": "a", "mode": "sideways"}""", 1, "sideways"),
            Triple("""{"do": "start", "phone": "c", "tone_hz": 4000}""", 1, "tone_hz"),
        )
        for ((steps, number, word) in rows) {
            val reason = failure(play("96-bad-shape.json" to scenario(steps)).single().second)
            assertTrue("$steps\ngot: $reason", reason.contains("step $number") && reason.contains(word))
        }
        // A phone with no user is a setup error naming the step and the phone, before anything is played.
        val two = Endpoint(TestServer.host, TestServer.port, TestServer.kind, TestServer.endpoint.users.take(2))
        val dir = Files.createTempDirectory("wisesip-conformance").toFile()
        try {
            File(dir, "95-no-user.json").writeText(scenario("""{"do": "wait", "ms": 1}, {"do": "start", "phone": "c"}"""))
            val reason = failure(ScenarioRunner(two).runDir(dir).single().second)
            assertTrue(reason, reason.contains("setup") && reason.contains("step 2") && reason.contains("phone c"))
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun aWrongToneInScenario14FailsAtItsStep() {
        val original = File(bridgeScenarios, "14-two-accounts-conference.json").readText()
        val right = """{"expect": "tone", "phone": "bridge", "hz": 1000, "present": false}"""
        assertTrue("scenario 14 no longer has that step", original.contains(right))
        val wrong = original.replace(right, """{"expect": "tone", "phone": "bridge", "hz": 1000, "present": true, "within_ms": 1500}""")
        val why = failure(play("14-wrong-tone.json" to wrong).single().second)
        assertTrue(why, why.contains("step 33") && why.contains("1000"))
    }

    @Test
    fun aListOfUsersThatIsNotTwoToFourPairsIsARunError() {
        assertEquals(listOf("a", "b"), parseUsers("a:1,b:2").map { it.name })
        assertEquals(4, parseUsers("a:1,b:2,c:3,d:4").size)
        for (bad in listOf("a:1", "a:1,b:2,c:3,d:4,e:5", "a:1,b", "a:1,:2", "a:1,b:")) {
            assertThrows(bad, IllegalArgumentException::class.java) { parseUsers(bad) }
        }
    }
}
