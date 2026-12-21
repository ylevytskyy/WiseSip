package org.wisesip

import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.concurrent.thread
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.onEach
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.wisesip.conformance.TONE_PRESENT
import org.wisesip.conformance.goertzel
import org.wisesip.internal.BridgeCore
import org.wisesip.internal.CoreBridge
import org.wisesip.internal.CoreEvent
import org.wisesip.internal.NativeBridgeCore
import org.wisesip.internal.NativeCoreBridge

/** Commands that name their call, and what waits for what, with a real Bridge and real phones: a and b in the accounts, c and d outside. */
class AccountsCallTest {
    private val users = TestServer.endpoint.users.map { Account(it.name, it.password, TestServer.host, TestServer.port) }

    private fun within(body: suspend CoroutineScope.() -> Unit) = runBlocking(Dispatchers.Default) { withTimeout(90_000, body) }

    private suspend fun awaitTrue(what: String, condition: suspend () -> Boolean) {
        val until = System.nanoTime() + 10_000_000_000L
        while (!condition()) {
            if (System.nanoTime() > until) throw AssertionError("timed out waiting for $what")
            delay(10)
        }
    }

    /** Runs [body] on a thread of its own for at most 8 s, so that a cycle fails the test instead of freezing it. */
    private fun limited(what: String, body: suspend () -> Unit) {
        var thrown: Throwable? = null
        val thread = thread(isDaemon = true) {
            try {
                runBlocking { body() }
            } catch (t: Throwable) {
                thrown = t
            }
        }
        thread.join(8_000)
        assertTrue("$what is stuck", !thread.isAlive)
        thrown?.let { throw it }
    }

    /** The real Bridge; keeps every mode as the Core told it, whatever the SDK makes of it. */
    private class SeenBridge(val inner: BridgeCore) : BridgeCore by inner {
        val modes = ConcurrentHashMap<Long, CopyOnWriteArrayList<Int>>()

        override var onMode: ((phone: Long, mode: Int) -> Unit)? = null
            set(value) {
                field = value
                inner.onMode = { phone, mode ->
                    modes.computeIfAbsent(phone) { CopyOnWriteArrayList() } += mode
                    value?.invoke(phone, mode)
                }
            }

        fun of(phone: Long): List<Int> = modes[phone]?.toList() ?: emptyList()
    }

    /** Holds the end of call [held] back, and all that follows it, until [gate] opens. */
    private class HeldEndCore(inner: CoreBridge, held: Long, gate: CompletableDeferred<Unit>) : CoreBridge by inner {
        override val events = inner.events.onEach {
            if (it is CoreEvent.CallChanged && it.call.id == held && it.call.state is CallState.Ended) gate.await()
        }
    }

    /** The newest 400 ms that a far phone heard. */
    private class Heard {
        private val samples = ArrayDeque<Short>()

        fun add(piece: ShortArray) = synchronized(samples) {
            samples.addAll(piece.asList())
            while (samples.size > 19_200) samples.removeFirst()
        }

        /** Whether the Bridge's microphone (1000 Hz) is in it. */
        fun microphone(): Boolean =
            goertzel(synchronized(samples) { samples.toShortArray() }, 1_000, 48_000) > TONE_PRESENT
    }

    /** What must not change: the Core's modes of both phones, and what each far end gets. */
    private data class Picture(
        val modesA: List<Int>,
        val modesB: List<Int>,
        val heldAtC: Boolean,
        val heldAtD: Boolean,
        val microphoneAtC: Boolean,
        val microphoneAtD: Boolean,
        val cameraAtC: Boolean,
        val cameraAtD: Boolean,
    )

    /** Call 1 of a has ended in the Core and not yet in the SDK; call 2 of a, and a call of b, are active. */
    private inner class Race {
        val gate = CompletableDeferred<Unit>()
        val bridge = SeenBridge(NativeBridgeCore.start(48_000, 1_000))
        val cores = ConcurrentHashMap<Account, CoreBridge>()
        val accounts = Accounts(MediaOptions.Synthetic, null, bridge, { account, handle ->
            val core = NativeCoreBridge.start(account, 48_000, bridge = handle).also { cores[account] = it }
            if (account == users[0]) HeldEndCore(core, 1L, gate) else core
        }, Dispatchers.Default)
        val heard = List(2) { Heard() }
        lateinit var far: List<Phone>
        lateinit var ended: Call
        lateinit var current: Call
        lateinit var other: Call
        lateinit var farCurrent: Call
        lateinit var farOther: Call
        val keyA get() = cores.getValue(users[0]).phoneKey
        val keyB get() = cores.getValue(users[1]).phoneKey

        private suspend fun connect(from: Account, to: Phone, target: Account): Pair<Call, Call> {
            var dialled: Call? = null
            // The Core frees the phone for the next dial once the last call has ended there.
            awaitTrue("a free phone") {
                try {
                    dialled = accounts.startCall(from, target.user, video = true)
                    true
                } catch (e: PhoneException) {
                    if (e.error != PhoneError.Busy) throw e
                    false
                }
            }
            val incoming = to.incomingCall.first { it != null }!!
            incoming.answer(true)
            incoming.awaitConnected()
            return dialled!! to incoming
        }

        suspend fun start() {
            far = users.drop(2).mapIndexed { i, user ->
                Phone.register(user, MediaOptions.Synthetic).also { phone -> phone.onAudio = { samples, _ -> heard[i].add(samples) } }
            }
            val near = users.take(2).map { accounts.add(it) }
            near.forEach { phone -> phone.registration.first { it is Registration.Registered } }
            connect(users[1], far[1], users[3]).let { (call, theirs) -> other = call; farOther = theirs }
            other.mode.first { it == Accounts.Mode.Private }
            val (first, farFirst) = connect(users[0], far[0], users[2])
            ended = first
            ended.awaitConnected()
            ended.mode.first { it == Accounts.Mode.Private }
            farFirst.hangUp()
            farFirst.awaitEnded()
            connect(users[0], far[0], users[2]).let { (call, theirs) -> current = call; farCurrent = theirs }
            awaitTrue("the mode of call 2 in the Core") { bridge.of(keyA).let { 0 in it && it.last() == 2 } }
            assertEquals(2L, current.id)
            assertEquals("the SDK does not know of the end", CallState.Active, ended.state.value)
        }

        suspend fun picture(): Picture {
            delay(900)
            suspend fun decoded() = listOf(farCurrent, farOther).map { it.stats()?.videoFramesDecoded ?: -1L }
            val before = decoded()
            delay(900)
            val after = decoded()
            return Picture(
                bridge.of(keyA), bridge.of(keyB), farCurrent.isRemoteOnHold.value, farOther.isRemoteOnHold.value,
                heard[0].microphone(), heard[1].microphone(), after[0] > before[0], after[1] > before[1],
            )
        }

        suspend fun stop() {
            gate.complete(Unit)
            try {
                accounts.stop()
            } finally {
                far.forEach { it.stop() }
            }
        }
    }

    /** [prepare] puts the calls in a state that [command], given to call 2, would change; [expected] says which state that is. */
    private fun race(
        prepare: suspend (Race) -> Unit,
        expected: (Picture) -> Boolean,
        commands: List<(Race) -> Unit>,
    ) = within {
        val race = Race()
        try {
            race.start()
            prepare(race)
            val before = race.picture()
            assertTrue("the calls are not as this test needs them: $before", expected(before))
            for (command in commands) {
                val error = runCatching { command(race) }.exceptionOrNull()
                val after = race.picture()
                assertEquals("call 2 and b's call after the command for call 1 (which gave $error)", before, after)
                assertEquals(PhoneError.NoSuchCall, (error as PhoneException).error)
            }
            // Once the end is known the next call is the SDK's current one too.
            race.gate.complete(Unit)
            race.current.awaitConnected()
            assertTrue(race.ended.state.value is CallState.Ended)
            race.accounts.focus(race.current)
        } finally {
            race.stop()
        }
    }

    @Test
    fun aHoldForACallWhoseEndIsNotKnownYetDoesNotHoldTheNextCall() = race(
        prepare = {},
        expected = { it.modesA.last() == 2 && !it.heldAtC && it.microphoneAtC && it.cameraAtC },
        commands = listOf { it.accounts.hold(it.ended) },
    )

    @Test
    fun aFocusForACallWhoseEndIsNotKnownYetDoesNotOpenTheNextCall() = race(
        prepare = { race ->
            race.accounts.focus(race.other)
            awaitTrue("call 2 on hold") { race.bridge.of(race.keyA).last() == 1 && race.farCurrent.isRemoteOnHold.value }
        },
        expected = { it.modesA.last() == 1 && it.heldAtC && !it.microphoneAtC && !it.cameraAtC && it.microphoneAtD },
        commands = listOf { it.accounts.focus(it.ended) },
    )

    @Test
    fun aMergeWithACallWhoseEndIsNotKnownYetDoesNotMergeTheNextCall() = race(
        prepare = {},
        expected = { it.modesA.last() == 2 && it.modesB.last() == 1 && it.heldAtD && !it.microphoneAtD && !it.cameraAtD },
        commands = listOf(
            { it.accounts.merge(listOf(it.other, it.ended)) },
            { it.accounts.merge(listOf(it.ended, it.other)) },
        ),
    )

    @Test
    fun aSplitOfACallWhoseEndIsNotKnownYetDoesNotSplitTheNextCall() = race(
        prepare = { race ->
            race.mergeInTheCore()
            awaitTrue("both merged") {
                race.bridge.of(race.keyA).last() == 3 && race.bridge.of(race.keyB).last() == 3 && !race.farOther.isRemoteOnHold.value
            }
        },
        expected = { it.modesA.last() == 3 && it.modesB.last() == 3 && it.microphoneAtC && it.microphoneAtD && it.cameraAtD },
        commands = listOf { it.accounts.split(it.ended) },
    )

    /** Past the SDK, which takes call 1 for the current one still. */
    private fun Race.mergeInTheCore() = bridge.merge(listOf(keyA, keyB), listOf(current.id, other.id))

    @Test
    fun holdOfACallThatIsHeldIsAcceptedAgain() = within {
        val calls = Calls()
        try {
            calls.start()
            repeat(3) { calls.accounts.hold(calls.near[0]) }
            calls.near[0].mode.first { it == Accounts.Mode.Held }
            repeat(3) { calls.accounts.hold(calls.near[0]) }
            assertEquals(Accounts.Mode.Held, calls.near[0].mode.value)
        } finally {
            calls.stop()
        }
    }

    /** All that a far phone heard since [clear], from which the loudest 20 ms at a frequency can be asked. */
    private class Ear {
        private val samples = ArrayList<Short>()

        fun add(piece: ShortArray) = synchronized(samples) { samples.addAll(piece.asList()); Unit }
        fun clear() = synchronized(samples) { samples.clear() }

        fun loudest(hz: Int): Double {
            val all = synchronized(samples) { samples.toShortArray() }
            return (0..all.size - PIECE step PIECE / 4).maxOfOrNull { goertzel(all.copyOfRange(it, it + PIECE), hz, 48_000) } ?: 0.0
        }
    }

    /** A microphone that sounds at a frequency, in pieces of 20 ms. */
    private class Microphone(private val push: (ShortArray) -> Unit) {
        private var at = 0L

        fun piece(hz: Int) = push(ShortArray(PIECE) { (8_000 * Math.sin(2 * Math.PI * hz * at++ / 48_000)).toInt().toShort() })

        /** In the pace of a device. */
        suspend fun play(hz: Int, ms: Int) {
            val from = System.nanoTime()
            repeat(ms / 20) { n ->
                piece(hz)
                delay(maxOf(0, (n + 1) * 20L - (System.nanoTime() - from) / 1_000_000))
            }
        }
    }

    /**
     * What c hears at the old and at the new frequency after [command], given with a backlog of 160 ms of the old one;
     * [lateMs] of the old one follow it.
     */
    private suspend fun heardAfter(lateMs: Int, prepare: suspend (Calls) -> Unit, command: (Calls) -> Unit): Pair<Double, Double> {
        val calls = Calls()
        val ear = Ear()
        try {
            calls.start()
            prepare(calls)
            val microphone = Microphone { calls.accounts.pushAudio(it, 48_000, 1) }
            microphone.play(OLD_HZ, 600)
            calls.far[0].onAudio = { samples, _ -> ear.add(samples) }
            microphone.play(OLD_HZ, 400)
            ear.clear() // c has its own jitter buffer, with nothing of the microphone in it
            repeat(8) { microphone.piece(OLD_HZ) }
            command(calls)
            microphone.play(OLD_HZ, lateMs)
            microphone.play(NEW_HZ, 1_500)
            return ear.loudest(OLD_HZ) to ear.loudest(NEW_HZ)
        } finally {
            calls.stop()
        }
    }

    /**
     * The Core's R18, which Kotlin relies on. Each is done again with the old sound going on after the command, which c
     * must hear then: one piece after an unmute, and more where SIP has to resume the call first.
     */
    @Test
    fun anUnmuteAFocusAndAMergeWithABacklogGiveTheFarEndNothingFromBeforeThem() = within {
        val commands = mapOf<String, Triple<Int, suspend (Calls) -> Unit, (Calls) -> Unit>>(
            "an unmute" to Triple(
                20,
                { calls ->
                    calls.phones[0].isMuted = true
                    calls.accounts.focus(calls.near[0])
                    calls.near[0].mode.first { it == Accounts.Mode.Private }
                },
                { it.phones[0].isMuted = false },
            ),
            "a focus" to Triple(600, {}, { it.accounts.focus(it.near[0]) }),
            "a merge" to Triple(600, {}, { it.accounts.merge(it.near) }),
        )
        for ((name, steps) in commands) for (late in listOf(false, true)) {
            val (old, new) = heardAfter(if (late) steps.first else 0, steps.second, steps.third)
            println("R18 $name, an old piece after it: $late: old %.2e, new %.2e".format(old, new))
            assertTrue("$name: c does not hear the microphone ($new)", new > TONE_PRESENT)
            if (late) {
                assertTrue("$name: this would not hear ${steps.first} ms of the old sound ($old)", old > TONE_PRESENT)
            } else {
                assertTrue("$name: c heard what was said before it ($old)", old < TONE_PRESENT / 4)
            }
        }
    }

    /** A call of a with c and one of b with d, and everything the accounts tell. */
    private inner class Calls {
        val accounts = Accounts(MediaOptions.Custom)
        val events = CopyOnWriteArrayList<String>()
        lateinit var far: List<Phone>
        lateinit var phones: List<Phone>
        lateinit var near: List<Call>
        lateinit var theirs: List<Call>

        fun listen(scope: CoroutineScope, call: () -> Call, handler: (AccountEvent) -> Unit) = scope.launch {
            accounts.events.collect { event ->
                when {
                    event is AccountEvent.ModeChanged && event.call === call() -> events += "mode:" + event.mode
                    event is AccountEvent.CallChanged && event.call === call() -> events += if (event.endedWhenDecided) "ended" else "call"
                }
                handler(event)
            }
        }

        suspend fun start() {
            far = users.drop(2).map { Phone.register(it, MediaOptions.Synthetic) }
            phones = users.take(2).map { accounts.add(it) }
            phones.forEach { phone -> phone.registration.first { it is Registration.Registered } }
            val made = (0..1).map { i ->
                val call = accounts.startCall(users[i], users[i + 2].user, video = false)
                val incoming = far[i].incomingCall.first { it != null }!!
                incoming.answer(false)
                call.awaitConnected()
                incoming.awaitConnected()
                call.mode.first { it == Accounts.Mode.Private }
                call to incoming
            }
            near = made.map { it.first }
            theirs = made.map { it.second }
            near[0].mode.first { it == Accounts.Mode.Held }
        }

        suspend fun stop() {
            limited("the stop of the accounts") { accounts.stop() }
            far.forEach { it.stop() }
        }
    }

    @Test
    fun aHandlerOfAModeThatBlocksOrIsSlowKeepsNoHangUpRemoteHangUpStopOrRemovalWaiting() {
        val actions = listOf<Pair<String, suspend (Calls) -> Unit>>(
            "a hang-up" to { it.near[0].hangUp(); it.theirs[0].awaitEnded(); it.near[0].awaitEnded() },
            "a remote hang-up" to { it.theirs[0].hangUp(); it.near[0].awaitEnded() },
            "a phone's stop" to { it.phones[0].stop() },
            "a removal" to { it.accounts.remove(users[0]) },
            "a stop of the accounts" to { it.accounts.stop() },
        )
        for (handler in listOf("events", "mode", "slow")) {
            for ((name, action) in actions) {
                within {
                    val calls = Calls()
                    val scope = CoroutineScope(Dispatchers.Unconfined)
                    val release = CountDownLatch(1)
                    val inHandler = CountDownLatch(1)
                    val armed = AtomicBoolean()
                    val block = {
                        inHandler.countDown()
                        if (handler == "slow") Thread.sleep(300) else release.await(30, TimeUnit.SECONDS)
                    }
                    try {
                        calls.start()
                        calls.listen(scope, { calls.near[0] }) {
                            if (handler != "mode" && armed.get() && it is AccountEvent.ModeChanged) block()
                        }
                        armed.set(true)
                        if (handler == "mode") scope.launch { calls.near[0].mode.collect { if (it == Accounts.Mode.Merged) block() } }
                        calls.accounts.merge(calls.near)
                        assertTrue(inHandler.await(5, TimeUnit.SECONDS))
                        limited("$name with a handler that blocks ($handler)") { action(calls) }
                        release.countDown()
                        awaitTrue("the ended event after $name ($handler): ${calls.events}") { "ended" in calls.events }
                        delay(50)
                        // R13 and R7: idle, once, just before the end, and nothing after it.
                        val told = calls.events.toList()
                        assertEquals("$name ($handler): $told", listOf("mode:Idle", "ended"), told.takeLast(2))
                        assertEquals("$name ($handler): $told", 1, told.count { it == "mode:Idle" })
                        assertEquals("$name ($handler): $told", 1, told.count { it == "ended" })
                    } finally {
                        release.countDown()
                        calls.stop()
                        scope.cancel()
                    }
                }
            }
        }
    }

    private companion object {
        /** 20 ms at 48000 Hz. */
        const val PIECE = 960

        /** Neither is the tone of the far phones. */
        const val OLD_HZ = 1_700
        const val NEW_HZ = 2_700
    }
}
