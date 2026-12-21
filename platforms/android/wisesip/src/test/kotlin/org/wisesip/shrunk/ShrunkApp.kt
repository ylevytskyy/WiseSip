package org.wisesip.shrunk

import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlin.system.exitProcess
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull
import org.wisesip.Account
import org.wisesip.AccountEvent
import org.wisesip.Accounts
import org.wisesip.EndToEnd
import org.wisesip.MediaOptions
import org.wisesip.MessageEvent
import org.wisesip.Phone
import org.wisesip.PhoneException
import org.wisesip.Registration

/**
 * A small app on the SDK's public API, which makes the JNI library look up everything that it finds by name. It is
 * shrunk by R8 with the rules an app gets and run in a JVM of its own (see `FreshJvmTest`). Arguments: host, port, and
 * two `user:password`. It prints one RESULT line for each thing that the library calls.
 */
fun main(args: Array<String>) {
    val (host, port) = args
    val users = args.drop(2).map { Account(it.substringBefore(':'), it.substringAfter(':'), host, port.toInt()) }
    val bridgeAudio = AtomicInteger()
    val phoneAudio = AtomicInteger()
    val pictures = AtomicInteger()
    val modes = CopyOnWriteArrayList<String>()
    var registered = false
    var connected = false
    var message = false
    var e2e = false

    // NativeException(int), thrown by the library: without it this is no PhoneException.
    val refused = try {
        Phone(users[0].copy(port = -1), MediaOptions.Custom).close()
        "nothing"
    } catch (e: PhoneException) {
        e.error.name
    } catch (e: Throwable) {
        e.toString()
    }
    println("RESULT refused=$refused")

    runBlocking(Dispatchers.Default) {
        withTimeoutOrNull(12_000) {
            val accounts = Accounts(MediaOptions.Synthetic)
            accounts.onAudio = { _, _ -> bridgeAudio.incrementAndGet() }
            CoroutineScope(Dispatchers.Unconfined).launch {
                accounts.events.collect { if (it is AccountEvent.ModeChanged) modes += it.mode.name }
            }
            val far = Phone(users[1], MediaOptions.Synthetic)
            far.onAudio = { _, _ -> phoneAudio.incrementAndGet() }
            val farMessage = CoroutineScope(Dispatchers.Default).async { far.messages.first() }
            val near = accounts.add(users[0])
            near.registration.first { it is Registration.Registered }
            far.registration.first { it is Registration.Registered }
            registered = true
            // Native.sendMessage, and the message part of NativeListener.onEvent.
            near.sendMessage(users[1].user, "text/plain", "shrunk".toByteArray())
            message = (farMessage.await() as? MessageEvent.Received)?.message?.text == "shrunk"
            val call = accounts.startCall(users[0], users[1].user, video = true)
            val incoming = far.incomingCall.first { it != null }!!
            CoroutineScope(Dispatchers.Default).launch { incoming.videoFrames.collect { pictures.incrementAndGet() } }
            incoming.answer(true)
            call.awaitConnected()
            connected = true
            while (bridgeAudio.get() < 5 || phoneAudio.get() < 5 || pictures.get() < 2 || modes.isEmpty()) delay(20)
            call.hangUp()
            incoming.awaitEnded()
            accounts.stop()
            far.stop()
        }
    }
    runBlocking(Dispatchers.Default) {
        withTimeoutOrNull(15_000) {
            val saves = AtomicInteger()
            fun endToEnd() = EndToEnd(ByteArray(32).also(java.security.SecureRandom()::nextBytes), null) { saves.incrementAndGet() }
            // Native.phoneStart with a key and the E2E kinds of NativeListener.onEvent (text, state).
            val near = Phone(users[0], MediaOptions.Custom, endToEnd = endToEnd())
            val far = Phone(users[1], MediaOptions.Custom, endToEnd = endToEnd())
            val farText = CoroutineScope(Dispatchers.Default).async { far.messages.first { it is MessageEvent.Received } }
            near.registration.first { it is Registration.Registered }
            far.registration.first { it is Registration.Registered }
            // Native.e2eSendText, Native.e2eSafetyNumber, Native.e2eExport.
            near.sendMessage(users[1].user, "shrunk e2e")
            val text = (farText.await() as MessageEvent.Received).message
            e2e = text.isEncrypted && text.text == "shrunk e2e" && saves.get() > 0 &&
                near.safetyNumber(users[1].user).length == 71 && near.exportEndToEndState().isNotEmpty()
            near.stop()
            far.stop()
        }
    }
    println("RESULT registered=$registered")
    println("RESULT connected=$connected")
    println("RESULT message=$message")
    println("RESULT e2e=$e2e")
    println("RESULT phoneAudio=${phoneAudio.get() > 0}")
    println("RESULT pictures=${pictures.get() > 0}")
    println("RESULT bridgeAudio=${bridgeAudio.get() > 0}")
    println("RESULT modes=${modes.firstOrNull()}")
    System.out.flush()
    exitProcess(0)
}
