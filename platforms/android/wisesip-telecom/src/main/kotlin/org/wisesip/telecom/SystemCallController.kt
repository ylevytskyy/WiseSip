package org.wisesip.telecom

import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.transformWhile
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import org.wisesip.Call
import org.wisesip.CallEndKind
import org.wisesip.CallState
import org.wisesip.Direction
import org.wisesip.Phone
import org.wisesip.PhoneException

/**
 * Keeps Telecom and a [Phone] in step: each call of [phone] is added to Telecom; what Telecom asks of a call (answer,
 * disconnect, hold, unhold) reaches the call and is confirmed or refused by what the call does; what happens to the
 * call in the SDK is reported to Telecom. [onRoute] gets the audio route Telecom chooses; [log] gets what could not be
 * reported (nothing here throws into the caller). Throws when Telecom refuses the registration of the app.
 */
internal class SystemCallController(
    private val phone: Phone,
    private val system: SystemCalls,
    private val config: TelecomConfig,
    private val scope: CoroutineScope,
    private val onRoute: (AudioRoute) -> Unit = {},
    private val log: (String, Throwable) -> Unit = { _, _ -> },
) : AutoCloseable {
    private val tracked = HashSet<Long>()
    private val sessions = CopyOnWriteArrayList<Job>()
    private val collector: Job

    init {
        system.register(config.supportsVideo)
        collector = scope.launch {
            phone.calls.collect { calls ->
                for (call in calls) {
                    if (tracked.add(call.id)) sessions += scope.launch { track(call) }
                }
            }
        }
    }

    /** Suspends until the reports of every call seen so far are made (the calls have ended). */
    suspend fun join() {
        for (session in sessions.toList()) session.join()
    }

    override fun close() {
        collector.cancel()
        for (session in sessions) session.cancel()
    }

    private suspend fun track(call: Call) {
        if (call.state.value is CallState.Ended) return
        val user = userPart(call.remote)
        val info = SystemCallInfo(
            address = user,
            displayName = user.ifEmpty { config.displayName },
            incoming = call.direction == Direction.Incoming,
            video = config.supportsVideo && call.hasVideo.value,
        )
        val session = Session(call)
        try {
            system.addCall(info, session) { control -> session.report(control, this) }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            log("Telecom did not take call ${call.id}", e)
        }
    }

    private enum class Reported { Nothing, Active, Held }

    /** One call: Telecom's requests of it, and its reports to Telecom. */
    private inner class Session(private val call: Call) : SystemCallRequests {
        @Volatile
        private var reported = Reported.Nothing

        /** Telecom itself ended the call: it is not told again. */
        @Volatile
        private var endedBySystem = false

        override suspend fun answer(video: Boolean) {
            val before = reported
            reported = Reported.Active
            try {
                call.answer(video && call.hasVideo.value)
            } catch (e: PhoneException) {
                reported = before
                throw e
            }
        }

        override suspend fun disconnect() {
            if (call.state.value is CallState.Ended) return
            endedBySystem = true
            try {
                if (call.state.value == CallState.Incoming) call.decline() else call.hangUp()
            } catch (e: PhoneException) {
                endedBySystem = false
                throw e
            }
        }

        override suspend fun setActive() {
            if (!call.isOnHold.value) return
            change(Reported.Active, held = false) { call.resume() }
        }

        override suspend fun setInactive() {
            if (call.isOnHold.value) return
            change(Reported.Held, held = true) { call.hold() }
        }

        /** Runs [command] and confirms when the call's hold flag has become [held]; refuses when it does not within 4 s. */
        private suspend fun change(to: Reported, held: Boolean, command: () -> Unit) {
            val before = reported
            reported = to
            try {
                command()
                val reached = withTimeoutOrNull(HOLD_TIMEOUT_MS) { call.isOnHold.first { it == held } }
                check(reached != null) { "the call did not ${if (held) "go on" else "come off"} hold in time" }
            } catch (e: Exception) {
                reported = before
                throw e
            }
        }

        /** Tells Telecom what the call does, until it has ended. */
        suspend fun report(control: SystemCallControl, scope: CoroutineScope) {
            val routes = scope.launch { control.route.collect(onRoute) }
            combine(call.state, call.isOnHold) { state, held -> state to held }
                .transformWhile { emit(it); it.first !is CallState.Ended }
                .collect { (state, held) ->
                    try {
                        tell(control, state, held)
                    } catch (e: CancellationException) {
                        throw e
                    } catch (e: Exception) {
                        log("Telecom refused a report of call ${call.id}", e)
                    }
                }
            routes.cancel()
        }

        private suspend fun tell(control: SystemCallControl, state: CallState, held: Boolean) {
            when {
                state is CallState.Ended -> if (!endedBySystem) control.disconnect(causeOf(state.end.kind))
                state != CallState.Active -> Unit
                held -> if (reported != Reported.Held) {
                    reported = Reported.Held
                    control.setInactive()
                }
                reported != Reported.Active -> {
                    val before = reported
                    reported = Reported.Active
                    // A call that has never been reported was answered in the app, not on a system screen.
                    if (call.direction == Direction.Incoming && before == Reported.Nothing) {
                        control.answer(call.hasVideo.value)
                    } else {
                        control.setActive()
                    }
                }
            }
        }
    }

    private fun causeOf(kind: CallEndKind): SystemDisconnect = when (kind) {
        CallEndKind.RemoteHangup -> SystemDisconnect.Remote
        CallEndKind.Missed -> SystemDisconnect.Missed
        CallEndKind.LocalHangup, CallEndKind.LocalDeclined -> SystemDisconnect.Local
        CallEndKind.Busy -> SystemDisconnect.Busy
        else -> SystemDisconnect.Error
    }

    private companion object {
        /** Telecom gives a request 5 s. */
        const val HOLD_TIMEOUT_MS = 4_000L
    }
}

/** The user part of a SIP address: `sip:2003@host;x=y` and `2003` both give `2003`. */
internal fun userPart(remote: String): String = remote.substringAfter(':', remote).substringBefore('@').substringBefore(';')
