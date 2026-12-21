package org.wisesip.conformance

import java.io.File
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.SerializationException
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import org.wisesip.AccountEvent
import org.wisesip.Account
import org.wisesip.Accounts
import org.wisesip.Call
import org.wisesip.CallEndKind
import org.wisesip.CallState
import org.wisesip.EndToEnd
import org.wisesip.IncomingMessage
import org.wisesip.MessageEvent
import org.wisesip.MessageFailure
import org.wisesip.MessageId
import org.wisesip.MediaOptions
import org.wisesip.Phone
import org.wisesip.PhoneError
import org.wisesip.PhoneException
import org.wisesip.Registration
import org.wisesip.Endpoint
import org.wisesip.TestServer
import org.wisesip.Transport

/*
 * The Kotlin runner of the conformance suite. The format and what a runner must do are in
 * conformance/README.md; the reference runner is crates/wisesip-abi/tests/conformance.rs.
 * It uses the public API of the SDK only (`Phone`, `Call`, the flows).
 */

/** A scenario that cannot be played; the text names the step and the cause. */
internal class ScenarioError(message: String) : Exception(message)

internal sealed interface Outcome {
    data object Pass : Outcome
    data class Skip(val why: String) : Outcome
    data class Fail(val why: String) : Outcome
}

// ---- Names ------------------------------------------------------------------------------------

private fun snake(camel: String): String = camel.replace(Regex("(?<=[a-z])(?=[A-Z])"), "_").lowercase()

private val ERRORS: Map<String, PhoneError> =
    PhoneError.entries.filter { it != PhoneError.AbiMismatch }.associateBy { snake(it.name) }
private val ENDS: Map<String, CallEndKind> = CallEndKind.entries.associateBy { snake(it.name) }
private val CALL_STATES = listOf("calling", "ringing", "incoming", "active", "ended")
private val REGISTRATION_STATES = listOf("registering", "registered", "failed", "lost", "stopped")
private val SERVER_KINDS = listOf("testproxy", "pbx")
private val PHONES = listOf("a", "b", "c", "d")
private val MODES = Accounts.Mode.entries.associateBy { it.name.lowercase() }

/** The user of a sender: `sip:1002@host` (a plain message) and `1002@host` (an end-to-end text) both give `1002`. */
internal fun userOf(from: String): String {
    val rest = from.substringAfter(':', "").takeIf { from.substringBefore(':').lowercase() in listOf("sip", "sips") } ?: from
    return rest.takeWhile { it != '@' && it != ';' }
}

/** The index `Step.Expecting.phone` has for the Bridge's speaker (`"phone": "bridge"` of `expect tone`). */
private const val BRIDGE = 4

private fun nameOf(error: PhoneError?): String = error?.let { snake(it.name) } ?: "ok"

private fun nameOf(state: CallState): String = when (state) {
    CallState.Calling -> "calling"
    CallState.Ringing -> "ringing"
    CallState.Incoming -> "incoming"
    CallState.Active -> "active"
    is CallState.Ended -> "ended"
}

private fun nameOf(registration: Registration): String = when (registration) {
    Registration.Registering -> "registering"
    is Registration.Registered -> "registered"
    is Registration.Failed -> "failed"
    is Registration.Lost -> "lost"
    Registration.Stopped -> "stopped"
}

// ---- The scenario model -----------------------------------------------------------------------

internal sealed interface Target {
    data class Phone(val index: Int) : Target
    data class Literal(val text: String) : Target
}

internal sealed interface Action {
    data class Start(val refused: Boolean, val toneHz: Int?, val e2e: Boolean = false) : Action

    /** A plain text, or an end-to-end one; [to] is the phone that is the peer. [text] never shows in [toString]. */
    class SendText(val to: Int, val text: String, val encrypted: Boolean) : Action {
        override fun toString() = "SendText(to=${PHONES[to]}, ${text.length} chars, encrypted=$encrypted)"
    }
    data class Bridge(val phones: List<Int>, val toneHz: Int?) : Action
    data class Merge(val phones: List<Int>) : Action
    data object Split : Action
    data object Focus : Action
    data object BridgeHold : Action
    data class Dial(val target: Target, val video: Boolean) : Action
    data class Answer(val video: Boolean) : Action
    data object Decline : Action
    data object HangUp : Action
    data object Hold : Action
    data object Resume : Action
    data class Dtmf(val digits: String) : Action
    data class Mute(val on: Boolean) : Action
    data class Camera(val on: Boolean) : Action
    data object Stop : Action
    data class Wait(val ms: Long) : Action
}

/** What an `expect call` accepts as the end: one list for every server, or one per server kind. */
internal sealed interface EndSpec {
    /** The list the server of [kind] takes; null when a per-kind object has none for it. */
    fun forKind(kind: String): List<CallEndKind>?

    data class Plain(val list: List<CallEndKind>) : EndSpec {
        override fun forKind(kind: String) = list
    }

    data class PerKind(val lists: Map<String, List<CallEndKind>>) : EndSpec {
        override fun forKind(kind: String) = lists[kind]
    }
}

internal sealed interface Expect {
    data class RegistrationIs(val state: String) : Expect
    data class CallIs(
        val state: String,
        val video: Boolean?,
        val held: Boolean?,
        val remoteHeld: Boolean?,
        val ends: EndSpec?,
    ) : Expect
    data class Media(val audioFramesMin: Long, val picturesMin: Long) : Expect
    data class Tone(val hz: Int, val present: Boolean, val windowMs: Int) : Expect
    data class Leg(val mode: Accounts.Mode) : Expect

    /** The phone has received, since it started, a text from phone [from] with exactly [text]. [text] never shows in [toString]. */
    class Text(val from: Int, val text: String, val encrypted: Boolean) : Expect {
        override fun toString() = "Text(from=${PHONES[from]}, ${text.length} chars, encrypted=$encrypted)"
    }

    /** The far end has decrypted the newest text the phone sent (end-to-end only). */
    data object Delivered : Expect
}

internal sealed interface Step {
    data class Do(val phone: Int, val action: Action, val error: PhoneError?) : Step
    data class Expecting(val phone: Int, val what: Expect, val withinMs: Long) : Step
}

internal class Scenario(val name: String, val servers: List<String>, val steps: List<Step>) {
    /** The ends the `expect call` of step [number] (counted from 1) takes on a server of [kind]. */
    fun endsOf(number: Int, kind: String): List<CallEndKind>? =
        ((steps[number - 1] as Step.Expecting).what as Expect.CallIs).ends?.forKind(kind)
}

// ---- Reading a scenario -----------------------------------------------------------------------

/** The fields of one object; whatever is not taken is an unknown field. */
private class Fields(private val rest: MutableMap<String, JsonElement>) {
    fun take(name: String): JsonElement? = rest.remove(name)

    /** The text of string field [name] without taking it; null when it is not one. */
    fun peek(name: String): String? = (rest[name] as? JsonPrimitive)?.takeIf { it.isString }?.content

    fun string(name: String): String? {
        val value = take(name) ?: return null
        if (value !is JsonPrimitive || !value.isString) throw ScenarioError("field \"$name\" is not a string")
        return value.content
    }

    fun boolean(name: String): Boolean? {
        val value = take(name) ?: return null
        if (value !is JsonPrimitive || value.isString || value.content !in listOf("true", "false")) {
            throw ScenarioError("field \"$name\" is not true or false")
        }
        return value.content == "true"
    }

    fun count(name: String): Long? {
        val value = take(name) ?: return null
        val number = (value as? JsonPrimitive)?.takeIf { !it.isString }?.content?.toDoubleOrNull()
        if (number == null || !number.isFinite() || number < 0 || number != Math.floor(number)) {
            throw ScenarioError("field \"$name\" is not a whole number")
        }
        return number.toLong()
    }

    fun <T> required(name: String, value: T?): T = value ?: throw ScenarioError("field \"$name\" is missing")

    fun finish() {
        rest.keys.firstOrNull()?.let { throw ScenarioError("unknown field \"$it\"") }
    }

    companion object {
        fun of(value: JsonElement): Fields =
            Fields(LinkedHashMap((value as? JsonObject) ?: throw ScenarioError("not an object")))
    }
}

private fun phoneIndex(name: String): Int =
    PHONES.indexOf(name).takeIf { it >= 0 } ?: throw ScenarioError("unknown phone \"$name\"")

private fun phoneOf(fields: Fields): Int = phoneIndex(fields.required("phone", fields.string("phone")))

/** A list of phone names, each once. */
private fun phoneList(fields: Fields, name: String): List<Int> {
    val value = fields.take(name) ?: throw ScenarioError("field \"$name\" is missing")
    if (value !is JsonArray) throw ScenarioError("field \"$name\" is not a list")
    val phones = value.map {
        phoneIndex((it as? JsonPrimitive)?.takeIf { p -> p.isString }?.content ?: throw ScenarioError("a phone is not a string"))
    }
    if (phones.isEmpty() || phones.toSet().size != phones.size) {
        throw ScenarioError("field \"$name\" must name each phone once")
    }
    return phones
}

/** A tone of 1 to 3999 Hz. */
private fun toneOf(fields: Fields, name: String): Int? {
    val hz = fields.count(name) ?: return null
    if (hz !in 1..3999) throw ScenarioError("field \"$name\" is $hz, wanted 1 to 3999")
    return hz.toInt()
}

/** A list of ends by their names. */
private fun endList(items: List<JsonElement>): List<CallEndKind> = items.map { item ->
    if (item !is JsonPrimitive || !item.isString) throw ScenarioError("an end is not a string")
    ENDS[item.content] ?: throw ScenarioError("unknown end \"${item.content}\"")
}

private fun endSpec(value: JsonElement): EndSpec = when (value) {
    is JsonArray -> EndSpec.Plain(endList(value))
    is JsonObject -> {
        val lists = LinkedHashMap<String, List<CallEndKind>>()
        for ((kind, list) in value) {
            if (kind !in SERVER_KINDS) throw ScenarioError("end names \"$kind\", which is not a server kind")
            if (list !is JsonArray) throw ScenarioError("end of server $kind is not a list")
            lists[kind] = try {
                endList(list)
            } catch (e: ScenarioError) {
                throw ScenarioError("end of server $kind: ${e.message}")
            }
        }
        EndSpec.PerKind(lists)
    }
    else -> throw ScenarioError("field \"end\" is not a list of ends or an object")
}

private fun parseDo(action: String, fields: Fields): Step.Do {
    // A wait cannot be refused, so it has no "error": there the field is an unknown one.
    val error = if (action != "wait") fields.string("error") else null
    val wanted = error?.let { ERRORS[it] ?: throw ScenarioError("unknown command error \"$it\"") }
    var phone = 0
    val parsed: Action = when (action) {
        "start" -> {
            phone = phoneOf(fields)
            val refused = when (val account = fields.string("account")) {
                null -> false
                "refused" -> true
                else -> throw ScenarioError("unknown account \"$account\"")
            }
            Action.Start(refused, toneOf(fields, "tone_hz"), fields.boolean("e2e") ?: false)
        }
        "send_text" -> {
            phone = phoneOf(fields)
            val to = phoneIndex(fields.required("to", fields.string("to")))
            Action.SendText(to, fields.required("text", fields.string("text")), fields.boolean("encrypted") ?: false)
        }
        "bridge" -> {
            val phones = phoneList(fields, "phones")
            phone = phones.first()
            Action.Bridge(phones, toneOf(fields, "tone_hz"))
        }
        "merge" -> {
            val phones = phoneList(fields, "phones")
            phone = phones.first()
            Action.Merge(phones)
        }
        "split", "focus", "bridge_hold" -> {
            phone = phoneOf(fields)
            when (action) {
                "split" -> Action.Split
                "focus" -> Action.Focus
                else -> Action.BridgeHold
            }
        }
        "dial" -> {
            phone = phoneOf(fields)
            val to = fields.string("to")
            val target = fields.string("target")
            val resolved = when {
                to != null && target == null -> Target.Phone(phoneIndex(to))
                to == null && target != null -> Target.Literal(target)
                else -> throw ScenarioError("dial takes one of \"to\" and \"target\"")
            }
            Action.Dial(resolved, fields.boolean("video") ?: false)
        }
        "answer" -> {
            phone = phoneOf(fields)
            Action.Answer(fields.boolean("video") ?: false)
        }
        "decline", "hang_up", "hold", "resume", "stop" -> {
            phone = phoneOf(fields)
            when (action) {
                "decline" -> Action.Decline
                "hang_up" -> Action.HangUp
                "hold" -> Action.Hold
                "resume" -> Action.Resume
                else -> Action.Stop
            }
        }
        "dtmf" -> {
            phone = phoneOf(fields)
            Action.Dtmf(fields.required("digits", fields.string("digits")))
        }
        "mute", "camera" -> {
            phone = phoneOf(fields)
            val on = fields.required("on", fields.boolean("on"))
            if (action == "mute") Action.Mute(on) else Action.Camera(on)
        }
        "wait" -> Action.Wait(fields.required("ms", fields.count("ms")))
        else -> throw ScenarioError("unknown do \"$action\"")
    }
    fields.finish()
    return Step.Do(phone, parsed, wanted)
}

private fun parseExpect(expect: String, fields: Fields): Step.Expecting {
    // Only a tone can be heard on the Bridge's speaker.
    val phone = if (expect == "tone" && fields.peek("phone") == "bridge") {
        fields.take("phone")
        BRIDGE
    } else {
        phoneOf(fields)
    }
    val within = fields.count("within_ms") ?: 10_000
    val what: Expect = when (expect) {
        "registration" -> {
            val state = fields.required("state", fields.string("state"))
            if (state !in REGISTRATION_STATES) throw ScenarioError("unknown registration state \"$state\"")
            Expect.RegistrationIs(state)
        }
        "call" -> {
            val state = fields.required("state", fields.string("state"))
            if (state !in CALL_STATES) throw ScenarioError("unknown call state \"$state\"")
            val ends = fields.take("end")?.let(::endSpec)
            Expect.CallIs(state, fields.boolean("video"), fields.boolean("held"), fields.boolean("remote_held"), ends)
        }
        "media" -> Expect.Media(fields.count("audio_frames_min") ?: 0, fields.count("pictures_min") ?: 0)
        "tone" -> {
            val hz = fields.required("hz", fields.count("hz"))
            val present = fields.required("present", fields.boolean("present"))
            val window = fields.count("window_ms") ?: 500
            if (window !in 400..5000) throw ScenarioError("field \"window_ms\" is $window, wanted 400 to 5000")
            Expect.Tone(hz.toInt(), present, window.toInt())
        }
        "text" -> {
            val from = phoneIndex(fields.required("from", fields.string("from")))
            Expect.Text(from, fields.required("text", fields.string("text")), fields.boolean("encrypted") ?: false)
        }
        "delivered" -> Expect.Delivered
        "leg" -> {
            val mode = fields.required("mode", fields.string("mode"))
            Expect.Leg(MODES[mode] ?: throw ScenarioError("unknown mode \"$mode\""))
        }
        else -> throw ScenarioError("unknown expect \"$expect\"")
    }
    fields.finish()
    return Step.Expecting(phone, what, within)
}

private fun parseStep(value: JsonElement): Step {
    val fields = Fields.of(value)
    val action = fields.string("do")
    val expect = fields.string("expect")
    return when {
        action != null && expect == null -> parseDo(action, fields)
        action == null && expect != null -> parseExpect(expect, fields)
        else -> throw ScenarioError("a step has exactly one of \"do\" and \"expect\"")
    }
}

/**
 * The first key an object of [text] holds twice, as `step N: key "k" appears twice` (without the
 * step for an object outside the steps), or null. The text is valid JSON already; kotlinx keeps
 * the last of two equal keys, so this is the only place a repeated key shows.
 */
private fun repeatedKey(text: String): String? {
    // One entry per open container: the keys of an object, null for an array.
    val open = ArrayList<MutableSet<String>?>()
    var step = 0
    var i = 0
    while (i < text.length) {
        when (text[i]) {
            '{' -> {
                // The scenario is depth 1, the steps array 2, a step 3.
                if (open.size == 2) step++
                open += HashSet<String>()
                i++
            }
            '[' -> {
                open += null
                i++
            }
            '}', ']' -> {
                open.removeAt(open.lastIndex)
                i++
            }
            '"' -> {
                var end = i + 1
                while (text[end] != '"') end += if (text[end] == '\\') 2 else 1
                var after = end + 1
                while (after < text.length && text[after].isWhitespace()) after++
                val keys = open.lastOrNull()
                if (keys != null && after < text.length && text[after] == ':') {
                    val key = (Json.parseToJsonElement(text.substring(i, end + 1)) as JsonPrimitive).content
                    if (!keys.add(key)) {
                        return (if (step > 0 && open.size >= 3) "step $step: " else "") + "key \"$key\" appears twice"
                    }
                }
                i = end + 1
            }
            else -> i++
        }
    }
    return null
}

/** A scenario, or why it cannot be played; the text of a step's error starts with its number. */
internal fun parseScenario(text: String): Scenario {
    val json = try {
        Json.parseToJsonElement(text)
    } catch (e: SerializationException) {
        throw ScenarioError("bad JSON: ${e.message?.lineSequence()?.first()}")
    }
    repeatedKey(text)?.let { throw ScenarioError(it) }
    val fields = Fields.of(json)
    val name = fields.required("name", fields.string("name"))
    val servers = (fields.take("servers") as? JsonArray)?.map {
        (it as? JsonPrimitive)?.takeIf { p -> p.isString }?.content ?: throw ScenarioError("a server is not a string")
    } ?: throw ScenarioError("field \"servers\" is not a list")
    val items = fields.take("steps") as? JsonArray ?: throw ScenarioError("field \"steps\" is not a list")
    fields.finish()
    val steps = items.mapIndexed { i, item ->
        try {
            parseStep(item)
        } catch (e: ScenarioError) {
            throw ScenarioError("step ${i + 1}: ${e.message}")
        }
    }
    // One Bridge, before the `start` of every phone it names.
    val started = HashSet<Int>()
    var bridged: List<Int>? = null
    steps.forEachIndexed { i, step ->
        val action = (step as? Step.Do)?.action
        if (action is Action.Bridge) {
            if (bridged != null) throw ScenarioError("step ${i + 1}: a second bridge step")
            started.firstOrNull { it in action.phones }?.let {
                throw ScenarioError("step ${i + 1}: bridge names phone ${PHONES[it]}, which is started already")
            }
            bridged = action.phones
        } else if (action is Action.Start) {
            started += step.phone
        }
    }
    // An end per server kind holds a list for every kind the scenario plays on.
    steps.forEachIndexed { i, step ->
        val ends = ((step as? Step.Expecting)?.what as? Expect.CallIs)?.ends as? EndSpec.PerKind
        val missing = ends?.let { servers.firstOrNull { kind -> kind !in it.lists } }
        if (missing != null) throw ScenarioError("step ${i + 1}: end has no list for server $missing")
    }
    return Scenario(name, servers, steps)
}

/** The kind of server `WISESIP_TEST_SERVER_KIND` names; any other makes the run an error. */
internal fun serverKind(given: String?): String {
    if (given == null) throw IllegalArgumentException("WISESIP_TEST_SERVER_KIND is not set (testproxy or pbx)")
    if (given !in SERVER_KINDS) {
        throw IllegalArgumentException("WISESIP_TEST_SERVER_KIND is \"$given\", not testproxy or pbx")
    }
    return given
}

/** A run is good when no scenario failed and at least one passed: a run that skipped them all proved nothing. */
internal fun runIsGood(outcomes: Iterable<Outcome>): Boolean =
    outcomes.any { it is Outcome.Pass } && outcomes.none { it is Outcome.Fail }

/** Prints the `CONFORMANCE` lines the gate reads; returns pass, skip and fail. */
internal fun report(results: List<Pair<String, Outcome>>): Triple<Int, Int, Int> {
    var pass = 0
    var skip = 0
    var fail = 0
    for ((name, outcome) in results) {
        when (outcome) {
            Outcome.Pass -> {
                pass++
                println("CONFORMANCE $name PASS")
            }
            is Outcome.Skip -> {
                skip++
                println("CONFORMANCE $name SKIP ${outcome.why}")
            }
            is Outcome.Fail -> {
                fail++
                println("CONFORMANCE $name FAIL ${outcome.why.replace('\n', ' ')}")
            }
        }
    }
    println("CONFORMANCE TOTAL pass=$pass skip=$skip fail=$fail")
    return Triple(pass, skip, fail)
}

// ---- Playing ----------------------------------------------------------------------------------

/**
 * The audio a tap was given, newest 10 s kept, every delivery counted (silence too). The window of an
 * `expect tone` is the last samples, and only samples received after the step started count towards it.
 */
private class AudioLog {
    private val lock = Any()
    private var ring = ShortArray(0)
    private var total = 0L
    private var rate = 0

    fun add(samples: ShortArray, sampleRate: Int) = synchronized(lock) {
        rate = sampleRate
        if (ring.isEmpty()) ring = ShortArray(sampleRate * KEPT_S)
        for (i in samples.indices) ring[((total + i) % ring.size).toInt()] = samples[i]
        total += samples.size
    }

    /** Samples received so far, and their rate (0 before the first delivery). */
    fun received(): Pair<Long, Int> = synchronized(lock) { total to rate }

    /** The last [n] samples; null when fewer are kept. */
    fun last(n: Int): ShortArray? = synchronized(lock) {
        if (n > minOf(total, ring.size.toLong())) {
            null
        } else {
            ShortArray(n) { ring[((total - n + it) % ring.size).toInt()] }
        }
    }

    private companion object {
        const val KEPT_S = 10
    }
}

/** The Bridge of a scenario, its phones and the audio of its speaker. */
private class BridgeState(val accounts: Accounts, val phones: List<Int>) {
    val audio = AudioLog()
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
}

/** One of the phones of a scenario, and what its flows told the runner. */
private class Slot(val name: String) {
    val index get() = name[0] - 'a'
    var phone: Phone? = null
    var account: Account? = null
    var stopped = false

    /** The newest mode the Bridge gave this phone; null until it has given one. */
    @Volatile
    var lastMode: Accounts.Mode? = null

    /** The messages the phone's `messages` gave, and the ids of the end-to-end texts the far end decrypted. */
    val texts = CopyOnWriteArrayList<IncomingMessage>()
    val deliveredIds: MutableSet<MessageId> = ConcurrentHashMap.newKeySet()

    /** The newest text the phone sent, as the receipt of the server named it. */
    @Volatile
    var lastText: Pair<MessageId, Boolean>? = null

    /** What this phone's audio tap was given. */
    val audio = AudioLog()
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)

    /** The Bridge's events of this phone's calls, in the order `Accounts` sent them: (see [CallEvent]). */
    val callEvents = CopyOnWriteArrayList<CallEvent>()

    /** Every call the phone was told about or dialled, by id, and the states each one showed. */
    private val calls = ConcurrentHashMap<Long, Call>()
    val callStates = ConcurrentHashMap<Long, MutableList<CallState>>()
    val registrations = CopyOnWriteArrayList<Registration>()

    /** Deliveries of received audio with at least one non-zero sample. */
    val audioFrames = AtomicLong()

    /** What the flows had shown when `stop()` returned: nothing may be added to it afterwards. */
    private var atStop: Pair<Int, Map<Long, Int>>? = null

    fun markStopped() {
        stopped = true
        atStop = registrations.size to callStates.mapValues { it.value.size }
    }

    /** Whether anything was reported after `stop()` returned. */
    fun reportedAfterStop(): Boolean {
        val (registrationCount, callCounts) = atStop ?: return false
        return registrations.size != registrationCount ||
            callStates.any { (id, history) -> history.size != (callCounts[id] ?: 0) }
    }

    fun running(): Phone = when {
        stopped -> throw ScenarioError("phone $name has been stopped")
        else -> phone ?: throw ScenarioError("phone $name has not been started")
    }

    /** Called from collectors that run on the phone's own threads: it only records. */
    fun track(call: Call) {
        if (calls.putIfAbsent(call.id, call) != null) return
        val history = CopyOnWriteArrayList<CallState>()
        callStates[call.id] = history
        scope.launch { call.state.collect { history += it } }
    }

    /** Calls that show Ended while their mode is not idle. */
    fun endedWithMode(): List<Long> =
        calls.filterValues { it.state.value is CallState.Ended && it.mode.value != Accounts.Mode.Idle }.keys.sorted()

    /** The phone's newest call: the highest id it was told about or dialled; null when it has none. */
    fun newest(): Call? = calls.keys.maxOrNull()?.let { calls[it] }
}

/**
 * Nothing about a call follows its end: of the calls in [ended], the last event is the call's own (not a mode
 * event), and none has a mode other than idle. [events] are (call id, is a mode event) in the order sent.
 * Null when it holds, else what does not.
 */
internal fun callEndBreach(name: String, events: List<CallEvent>, ended: Set<Long>, endedWithMode: List<Long>): String? {
    // By position: any event of a call after its first ended event (the first one that showed the call ended).
    for (id in events.map { it.id }.distinct().sorted()) {
        val at = events.indexOfFirst { it.id == id && it.ended }
        if (at >= 0 && events.drop(at + 1).any { it.id == id }) return "phone $name: an event of call $id follows its ended event"
    }
    for (id in ended.sorted()) {
        val last = events.lastOrNull { it.id == id } ?: continue
        if (last.mode) return "phone $name: a mode event of call $id follows its end"
    }
    endedWithMode.firstOrNull()?.let { return "phone $name: call $it is ended and its mode is not idle" }
    return null
}

/** One event of `Accounts` about a call, as the runner saw it: [mode] for a mode event; [ended] when the call showed Ended as it arrived. */
internal class CallEvent(val id: Long, val mode: Boolean, val ended: Boolean = false)

/** The runner's record of one `Accounts` event; null for an event that is not about a call. */
internal fun callEventOf(event: AccountEvent): CallEvent? = when (event) {
    is AccountEvent.ModeChanged -> CallEvent(event.call.id, true)
    // Whether the call showed Ended when the event was decided: the state now may be newer than the event.
    is AccountEvent.CallChanged -> CallEvent(event.call.id, false, event.endedWhenDecided)
    is AccountEvent.Incoming -> CallEvent(event.call.id, false)
    else -> null
}

private fun describe(call: Call?): String {
    if (call == null) return "no call"
    val state = call.state.value
    val end = (state as? CallState.Ended)?.end
    return "state=${nameOf(state)} video=${call.hasVideo.value} held=${call.isOnHold.value} " +
        "remote_held=${call.isRemoteOnHold.value} end=${end?.let { snake(it.kind.name) } ?: "none"} " +
        "sip_status=${end?.sipStatus ?: 0}"
}

/** Does the newest call fit what an `expect call` asks for? Null when it does, else what does not. */
private fun callMisfit(call: Call?, want: Expect.CallIs, ends: List<CallEndKind>?): String? {
    if (call == null) return "no call yet"
    val state = call.state.value
    return when {
        nameOf(state) != want.state -> "state is ${nameOf(state)}"
        want.video != null && call.hasVideo.value != want.video -> "video is ${call.hasVideo.value}"
        want.held != null && call.isOnHold.value != want.held -> "held is ${call.isOnHold.value}"
        want.remoteHeld != null && call.isRemoteOnHold.value != want.remoteHeld ->
            "remote_held is ${call.isRemoteOnHold.value}"
        ends != null -> {
            val kind = (state as? CallState.Ended)?.end?.kind
            if (kind == null || kind !in ends) "end is ${kind?.let { snake(it.name) } ?: "none"}" else null
        }
        else -> null
    }
}

internal const val TONE_PRESENT = 4.0e6
internal const val TONE_ABSENT = 4.0e5

/**
 * The Goertzel power of [samples] at [hz] when they are played at [rate], divided by the square of their
 * number (about A squared over 4 for a tone of amplitude A: 1.6e7 for the Core's 8000), so it does not
 * grow with the window. The judgement of conformance/README.md: present above [TONE_PRESENT], absent below [TONE_ABSENT].
 */
internal fun goertzel(samples: ShortArray, hz: Int, rate: Int): Double {
    if (samples.isEmpty()) return 0.0
    val omega = 2.0 * Math.PI * hz / rate
    val coefficient = 2.0 * Math.cos(omega)
    var s1 = 0.0
    var s2 = 0.0
    for (sample in samples) {
        val s0 = sample + coefficient * s1 - s2
        s2 = s1
        s1 = s0
    }
    val power = s1 * s1 + s2 * s2 - coefficient * s1 * s2
    return power / (samples.size.toDouble() * samples.size)
}

internal class ScenarioRunner(private val server: Endpoint) {
    private val kind = serverKind(server.kind)

    init {
        require(server.users.size in 2..4) { "WISESIP_TEST_USERS holds ${server.users.size} pairs, wanted 2 to 4" }
    }

    /** Every `*.json` of [dir], in name order, played or skipped. */
    fun runDir(dir: File): List<Pair<String, Outcome>> {
        val files = (dir.listFiles { f -> f.extension == "json" } ?: error("cannot read $dir")).sortedBy { it.name }
        return files.map { file ->
            val outcome = try {
                val scenario = parseScenario(file.readText())
                if (kind !in scenario.servers) {
                    Outcome.Skip("servers ${scenario.servers} lack \"$kind\"")
                } else {
                    play(scenario)
                    Outcome.Pass
                }
            } catch (e: ScenarioError) {
                Outcome.Fail(e.message ?: e.toString())
            } catch (e: Exception) {
                Outcome.Fail("${e::class.simpleName}: ${e.message}")
            }
            file.nameWithoutExtension to outcome
        }
    }

    /** The tone rates, other than 8 kHz, that this scenario's `expect tone` steps judged at. */
    private val toneRates = java.util.concurrent.ConcurrentHashMap.newKeySet<Int>()

    /** The Bridge of the scenario being played; null before its `bridge` step. */
    private var bridge: BridgeState? = null

    private fun play(scenario: Scenario) {
        // A phone with no user is a setup error: nothing of the scenario is played.
        scenario.steps.forEachIndexed { i, step ->
            val named = when (step) {
                is Step.Do -> when (val action = step.action) {
                    is Action.Bridge -> action.phones
                    is Action.Merge -> action.phones
                    is Action.Dial -> listOf(step.phone) + listOfNotNull((action.target as? Target.Phone)?.index)
                    is Action.SendText -> listOf(step.phone, action.to)
                    else -> listOf(step.phone)
                }
                is Step.Expecting ->
                    listOf(step.phone).filter { it != BRIDGE } + listOfNotNull((step.what as? Expect.Text)?.from)
            }
            named.firstOrNull { it >= server.users.size }?.let {
                throw ScenarioError("setup: step ${i + 1}: phone ${PHONES[it]} has no user in WISESIP_TEST_USERS (${server.users.size} given)")
            }
        }
        val slots = PHONES.map { Slot(it) }
        bridge = null
        var failure: Exception? = null
        try {
            scenario.steps.forEachIndexed { i, step -> runStep(i + 1, step, slots) }
        } catch (e: Exception) {
            failure = e
        }
        // The end of every scenario: stop every phone still running, then the call invariant.
        val shared = bridge
        for (slot in slots) {
            val phone = slot.phone ?: continue
            if (slot.stopped || slot.index in (shared?.phones ?: emptyList())) continue
            try {
                runBlocking { withTimeout(STOP_MS) { phone.stop() } }
            } catch (e: Exception) {
                failure = failure ?: ScenarioError("end of scenario: phone ${slot.name} did not stop: $e")
            }
            slot.markStopped()
        }
        // The phones of the Bridge, then the Bridge itself: it must stop ok.
        if (shared != null) {
            try {
                runBlocking { withTimeout(STOP_MS) { shared.accounts.stop() } }
            } catch (e: Exception) {
                failure = failure ?: ScenarioError("end of scenario: the Bridge did not stop ok: $e")
            }
            shared.phones.map { slots[it] }.filter { it.phone != null && !it.stopped }.forEach { it.markStopped() }
            shared.scope.cancel()
            failure = failure ?: shared.phones.firstOrNull { slots[it].phone == null }?.let {
                ScenarioError("end of scenario: the bridge step names phone ${PHONES[it]}, which was never started")
            }
        }
        bridge = null
        printObserved(scenario, slots)
        // The tone is judged at the rate the SDK delivers (48 kHz here, the README's 8 kHz window length in ms).
        for (rate in toneRates.sorted()) println("CONFORMANCE ${scenario.name} OBSERVED tone rate $rate Hz")
        toneRates.clear()
        val breach = if (failure == null) slots.firstNotNullOfOrNull(::invariantBreach) else null
        slots.forEach { it.scope.cancel() }
        failure?.let { throw it }
        breach?.let { throw ScenarioError("end of scenario: $it") }
    }

    /**
     * The call invariant as the public API shows it: of every call the phone was told about,
     * exactly one `Ended`, and it is the last state seen; nothing is reported after `stop()`
     * returned. The Core's own stopped event is not visible through the public API, and a phone
     * whose registration failed or was lost keeps that state at its stop (`state.rs`), so the
     * registration ends as `Stopped` (once, last) or, for such a phone, as `Failed` or `Lost`.
     */
    private fun invariantBreach(slot: Slot): String? {
        if (slot.phone == null) return null
        val stopped = slot.registrations.count { it is Registration.Stopped }
        val last = slot.registrations.last()
        if (stopped > 1) return "phone ${slot.name}: $stopped Stopped registrations, wanted 1"
        if (stopped == 1 && last !is Registration.Stopped) return "phone ${slot.name}: registrations after Stopped"
        if (stopped == 0 && last !is Registration.Failed && last !is Registration.Lost) {
            return "phone ${slot.name}: the registration ended as ${nameOf(last)}, wanted stopped, failed or lost"
        }
        callEndBreach(
            slot.name, slot.callEvents,
            slot.callStates.filterValues { h -> h.any { it is CallState.Ended } }.keys, slot.endedWithMode(),
        )?.let { return it }
        if (slot.reportedAfterStop()) return "phone ${slot.name}: something was reported after stop() returned"
        for ((id, history) in slot.callStates.toSortedMap()) {
            val ended = history.count { it is CallState.Ended }
            val endedLast = history.lastOrNull() is CallState.Ended
            if (ended != 1 || !endedLast) {
                return "phone ${slot.name}: call $id has $ended Ended states and " +
                    if (endedLast) "Ended last" else "Ended not last"
            }
        }
        return null
    }

    /** Prints what each phone saw end, so a run on a new server shows which ends it gives. */
    private fun printObserved(scenario: Scenario, slots: List<Slot>) {
        for (slot in slots) {
            for (r in slot.registrations) {
                if (r is Registration.Failed) {
                    println("CONFORMANCE ${scenario.name} OBSERVED phone ${slot.name} registration failed sip_status=${r.status ?: 0}")
                }
            }
            for ((id, history) in slot.callStates.toSortedMap()) {
                val end = (history.lastOrNull() as? CallState.Ended)?.end ?: continue
                println(
                    "CONFORMANCE ${scenario.name} OBSERVED phone ${slot.name} call $id " +
                        "end=${snake(end.kind.name)} sip_status=${end.sipStatus ?: 0}",
                )
            }
        }
    }

    /** Starts the phone of [slot]; returns the error the Core refused it with, null when it runs. */
    private fun start(slot: Slot, refused: Boolean, toneHz: Int?, e2e: Boolean): PhoneError? {
        if (slot.phone != null) throw ScenarioError("phone ${slot.name} is started twice")
        val user = server.users[slot.index]
        val account = Account(
            user = if (refused) "9999" else user.name,
            password = if (refused) "wrong" else user.password,
            domain = server.host,
            port = server.port,
            transport = Transport.Udp,
        )
        // The tone and the synthetic camera; a phone on the Bridge has the Bridge's microphone and no inputs of its own.
        val shared = bridge?.takeIf { slot.index in it.phones }
        if (e2e && shared != null) throw ScenarioError("phone ${slot.name} is on a bridge: e2e does not apply")
        // A fresh key of 32 random bytes and no saved state; the state is not kept.
        val endToEnd = if (e2e) EndToEnd(ByteArray(32).also { java.security.SecureRandom().nextBytes(it) }, null) { } else null
        val phone = try {
            shared?.accounts?.add(account) ?: Phone(account, MediaOptions.Synthetic, toneHz = toneHz ?: 0, endToEnd = endToEnd)
        } catch (e: PhoneException) {
            return e.error
        }
        slot.phone = phone
        slot.account = account
        phone.onAudio = { samples, rate ->
            slot.audio.add(samples, rate)
            if (samples.any { it.toInt() != 0 }) slot.audioFrames.incrementAndGet()
        }
        slot.scope.launch { phone.registration.collect { slot.registrations += it } }
        slot.scope.launch { phone.calls.collect { list -> list.forEach(slot::track) } }
        slot.scope.launch { phone.incomingCalls.collect(slot::track) }
        if (shared == null) {
            slot.scope.launch {
                phone.messages.collect { event ->
                    when (event) {
                        is MessageEvent.Received -> slot.texts += event.message
                        is MessageEvent.Delivered -> slot.deliveredIds += event.id
                        else -> Unit
                    }
                }
            }
        }
        return null
    }

    private fun runStep(number: Int, step: Step, slots: List<Slot>) {
        when (step) {
            is Step.Do -> {
                val slot = slots[step.phone]
                val answered = try {
                    perform(slot, step, slots)
                } catch (e: ScenarioError) {
                    throw ScenarioError("step $number: ${e.message}")
                }
                if (answered != step.error) {
                    throw ScenarioError(
                        "step $number: ${step.action} on phone ${slot.name}: " +
                            "answered ${nameOf(answered)}, wanted ${nameOf(step.error)}",
                    )
                }
            }
            is Step.Expecting -> expectStep(number, step, slots)
        }
    }

    /** Runs a `do`; returns the error the command was refused with, null when it was accepted. */
    private fun perform(slot: Slot, step: Step.Do, slots: List<Slot>): PhoneError? {
        fun attempt(command: () -> Unit): PhoneError? = try {
            command()
            null
        } catch (e: PhoneException) {
            e.error
        }

        // The public API reports no refusal of these three: a step that wants one cannot be shown.
        fun notObservable(what: String) {
            if (step.error != null) {
                throw ScenarioError("$what cannot be refused through the public API, so an error cannot be checked")
            }
        }
        return when (val action = step.action) {
            is Action.Start -> start(slot, action.refused, action.toneHz, action.e2e)
            is Action.SendText -> sendText(slot, action)
            is Action.Bridge -> {
                if (bridge != null) throw ScenarioError("a second bridge step")
                val accounts = try {
                    Accounts(MediaOptions.Synthetic, null, action.toneHz ?: 0)
                } catch (e: PhoneException) {
                    return e.error
                }
                val state = BridgeState(accounts, action.phones)
                accounts.onAudio = { samples, rate -> state.audio.add(samples, rate) }
                state.scope.launch {
                    accounts.events.collect { event ->
                        val slot = slots.firstOrNull { it.account?.user == event.account.user }
                        when (event) {
                            is AccountEvent.ModeChanged -> slot?.lastMode = event.mode
                            else -> Unit
                        }
                        callEventOf(event)?.let { slot?.callEvents?.add(it) }
                    }
                }
                bridge = state
                null
            }
            is Action.Merge, Action.Split, Action.Focus, Action.BridgeHold -> {
                val state = bridge ?: throw ScenarioError("no bridge step before this one")
                val calls = (if (action is Action.Merge) action.phones else listOf(step.phone)).map {
                    slots[it].running()
                    // A phone with no call: the Core answers wrong_state to every Bridge command.
                    slots[it].newest() ?: return PhoneError.WrongState
                }
                attempt {
                    when (action) {
                        is Action.Merge -> state.accounts.merge(calls)
                        Action.Split -> state.accounts.split(calls.single())
                        Action.Focus -> state.accounts.focus(calls.single())
                        else -> state.accounts.hold(calls.single())
                    }
                }
            }
            is Action.Dial -> {
                val phone = slot.running()
                val target = when (val t = action.target) {
                    is Target.Phone -> server.users[t.index].name
                    is Target.Literal -> t.text
                }
                val shared = bridge?.takeIf { slot.index in it.phones }
                val from = slot.account
                attempt {
                    slot.track(
                        if (shared != null && from != null) shared.accounts.startCall(from, target, action.video)
                        else phone.startCall(target, action.video),
                    )
                }
            }
            is Action.Stop -> {
                notObservable("stop")
                val phone = slot.running()
                val shared = bridge?.takeIf { slot.index in it.phones }
                val account = slot.account
                runBlocking {
                    withTimeout(STOP_MS) { if (shared != null && account != null) shared.accounts.remove(account) else phone.stop() }
                }
                slot.markStopped()
                null
            }
            is Action.Wait -> {
                Thread.sleep(action.ms)
                null
            }
            is Action.Mute -> {
                notObservable("mute")
                slot.running().isMuted = action.on
                null
            }
            is Action.Camera -> {
                notObservable("camera")
                slot.running().isCameraEnabled = action.on
                null
            }
            else -> {
                slot.running()
                // With no call the Core is handed id 0 and answers no_such_call; the public API has no
                // such command, so that answer is the runner's own.
                val call = slot.newest() ?: return PhoneError.NoSuchCall
                attempt {
                    when (action) {
                        is Action.Answer -> call.answer(action.video)
                        Action.Decline -> call.decline()
                        Action.HangUp -> call.hangUp()
                        Action.Hold -> call.hold()
                        Action.Resume -> call.resume()
                        is Action.Dtmf -> call.sendDtmf(action.digits)
                    }
                }
            }
        }
    }

    /** A `send_text` step: met when the server has answered the text with a 2xx, within 10 s. */
    private fun sendText(slot: Slot, action: Action.SendText): PhoneError? {
        val phone = slot.running()
        val peer = server.users[action.to].name
        val receipt = try {
            runBlocking {
                withTimeout(SEND_MS) {
                    if (action.encrypted) {
                        phone.sendMessage(peer, action.text)
                    } else {
                        phone.sendMessage(peer, "text/plain; charset=UTF-8", action.text.toByteArray(Charsets.UTF_8))
                    }
                }
            }
        } catch (e: PhoneException) {
            return e.error
        } catch (e: MessageFailure) {
            throw ScenarioError("the text of phone ${slot.name} was not taken: status ${e.status ?: "none"}, ${e.reason}")
        } catch (e: kotlinx.coroutines.TimeoutCancellationException) {
            throw ScenarioError("the text of phone ${slot.name} got no answer within $SEND_MS ms")
        }
        if (receipt.status !in 200..299) {
            throw ScenarioError("the text of phone ${slot.name} was not taken: status ${receipt.status}, answered outside 2xx")
        }
        slot.lastText = receipt.id to action.encrypted
        return null
    }

    /** The decoded pictures the call's counters show; null when the Core refuses them. */
    private fun decodedPictures(call: Call?): Long? = call?.let { runBlocking { it.stats() }?.videoFramesDecoded }

    private fun counters(name: String, call: Call?): String {
        val stats = call?.let { runBlocking { it.stats() } } ?: return "$name: none"
        return "$name: video rtp sent ${stats.videoRtpSent} received ${stats.videoRtpReceived}, " +
            "frames encoded ${stats.videoFramesEncoded} decoded ${stats.videoFramesDecoded}, " +
            "audio rtp sent ${stats.audioRtpSent} received ${stats.audioRtpReceived}"
    }

    /** Polls until the window of [log] holds the tone as asked (conformance/README.md: the window, the power, the judgement). */
    private fun expectTone(number: Int, step: Step.Expecting, what: Expect.Tone, log: AudioLog, who: String) {
        val deadline = System.nanoTime() + step.withinMs * 1_000_000
        val mark = log.received().first
        var misfit: String
        while (true) {
            val (total, rate) = log.received()
            if (rate != 0 && rate != 8000) toneRates += rate
            val window = if (rate == 0) 0 else what.windowMs * rate / 1000
            val samples = if (rate == 0) null else if (total - mark >= window) log.last(window) else null
            if (samples == null) {
                misfit = "less than ${what.windowMs} ms of audio since the step started"
            } else {
                val power = goertzel(samples, what.hz, rate)
                val holds = if (what.present) power > TONE_PRESENT else power < TONE_ABSENT
                if (holds) return
                misfit = "power ${"%.3g".format(power)} at ${what.hz} Hz, wanted " +
                    if (what.present) "above $TONE_PRESENT" else "below $TONE_ABSENT"
            }
            if (System.nanoTime() >= deadline) {
                throw ScenarioError(
                    "step $number: expect tone ${what.hz} Hz present=${what.present} on $who not met within ${step.withinMs} ms: $misfit",
                )
            }
            Thread.sleep(POLL_MS)
        }
    }

    private fun expectStep(number: Int, step: Step.Expecting, slots: List<Slot>) {
        val what0 = step.what
        if (what0 is Expect.Tone && step.phone == BRIDGE) {
            val state = bridge ?: throw ScenarioError("step $number: expect tone on the bridge, but no bridge step came before")
            expectTone(number, step, what0, state.audio, "the bridge")
            return
        }
        val slot = slots[step.phone]
        if ((what0 is Expect.Tone || what0 is Expect.Leg || what0 is Expect.Media) && slot.phone == null) {
            throw ScenarioError("step $number: phone ${slot.name} has not been started")
        }
        if ((what0 is Expect.Text || what0 is Expect.Delivered) && slot.phone == null) {
            throw ScenarioError("step $number: phone ${slot.name} has not been started")
        }
        if (what0 is Expect.Delivered && slot.lastText?.second != true) {
            throw ScenarioError("step $number: phone ${slot.name} has sent no encrypted text to be delivered")
        }
        if (what0 is Expect.Tone) {
            expectTone(number, step, what0, slot.audio, "phone ${slot.name}")
            return
        }
        val deadline = System.nanoTime() + step.withinMs * 1_000_000
        // Media is counted from the moment the step starts; pictures through the call's counters.
        val audio0 = slot.audioFrames.get()
        val baseCall = slot.newest()
        val media = step.what as? Expect.Media
        val pictures0 = if (media != null && media.picturesMin > 0) decodedPictures(baseCall) ?: 0L else 0L
        while (true) {
            val misfit: String? = when (val what = step.what) {
                is Expect.RegistrationIs ->
                    if (slot.registrations.any { nameOf(it) == what.state }) {
                        null
                    } else {
                        "registrations so far: ${slot.registrations.map(::nameOf)}"
                    }
                is Expect.CallIs -> {
                    val call = slot.newest()
                    val ends = what.ends?.let {
                        it.forKind(kind) ?: throw ScenarioError("step $number: no end for server $kind")
                    }
                    callMisfit(call, what, ends)?.let { "$it (${describe(call)})" }
                }
                is Expect.Tone -> error("unreachable")
                is Expect.Text -> {
                    val sender = server.users[what.from].name
                    val body = what.text.toByteArray(Charsets.UTF_8)
                    val arrived = slot.texts.any {
                        userOf(it.from) == sender && it.body.contentEquals(body) && it.isEncrypted == what.encrypted
                    }
                    if (arrived) null else "texts so far: ${slot.texts.size}"
                }
                is Expect.Delivered -> {
                    val id = slot.lastText?.first
                    if (id != null && id in slot.deliveredIds) null else "text ${id?.value ?: 0} is not delivered yet"
                }
                is Expect.Leg ->
                    if (slot.lastMode == what.mode) null else "the newest mode is ${slot.lastMode?.name?.lowercase() ?: "none yet"}"
                is Expect.Media -> {
                    val audio = slot.audioFrames.get() - audio0
                    val newest = slot.newest()
                    val pictures = when {
                        what.picturesMin == 0L -> 0L
                        else -> (decodedPictures(newest) ?: 0L) - (if (newest?.id == baseCall?.id) pictures0 else 0L)
                    }
                    if (audio >= what.audioFramesMin && pictures >= what.picturesMin) {
                        null
                    } else {
                        "audio frames $audio of ${what.audioFramesMin}, pictures $pictures of ${what.picturesMin}; " +
                            "counters of ${counters("a", slots[0].newest())}; of ${counters("b", slots[1].newest())}"
                    }
                }
            }
            if (misfit == null) return
            if (System.nanoTime() >= deadline) {
                throw ScenarioError(
                    "step $number: expect ${step.what} on phone ${slot.name} not met within ${step.withinMs} ms: $misfit",
                )
            }
            Thread.sleep(POLL_MS)
        }
    }

    private companion object {
        const val POLL_MS = 10L
        const val STOP_MS = 30_000L
        const val SEND_MS = 10_000L
    }
}
