package org.wisesip

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.Color
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.rule.GrantPermissionRule
import java.nio.ByteBuffer
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Rule
import org.junit.Test
import org.wisesip.media.VideoFrame

/**
 * The media of the Kotlin SDK on an emulator, against the PBX named by the instrumentation arguments
 * WISESIP_TEST_SERVER (host:port), WISESIP_TEST_SERVER_KIND and WISESIP_TEST_USERS
 * (user:password,user:password). The emulator reaches this Mac as 10.0.2.2.
 */
class MediaInstrumentedTest {
    @get:Rule
    val permissions: GrantPermissionRule =
        GrantPermissionRule.grant(Manifest.permission.RECORD_AUDIO, Manifest.permission.CAMERA)

    private val arguments = InstrumentationRegistry.getArguments()
    private val context: Context = InstrumentationRegistry.getInstrumentation().targetContext

    private fun argument(name: String): String =
        arguments.getString(name)?.takeIf { it.isNotBlank() } ?: error("instrumentation argument $name is not set")

    private val host = argument("WISESIP_TEST_SERVER").substringBeforeLast(':')
    private val port = argument("WISESIP_TEST_SERVER").substringAfterLast(':').toInt()
    private val users = argument("WISESIP_TEST_USERS").split(',').map { it.substringBefore(':') to it.substringAfter(':') }

    private fun account(index: Int) = Account(users[index].first, users[index].second, host, port)

    private fun distinctPixels(frame: VideoFrame): Int? {
        val bitmap = Bitmap.createBitmap(frame.width, frame.height, Bitmap.Config.ARGB_8888)
        if (!frame.copyInto(bitmap)) return null
        val pixels = IntArray(bitmap.width * bitmap.height)
        bitmap.getPixels(pixels, 0, bitmap.width, 0, 0, bitmap.width, bitmap.height)
        return pixels.toSet().size
    }

    /** A 640x480 NV21 picture whose left half is bright and whose right half is dark. */
    private fun halfBrightNv21(): List<ByteBuffer> {
        val luma = ByteBuffer.allocateDirect(WIDTH * HEIGHT)
        for (row in 0 until HEIGHT) for (column in 0 until WIDTH) luma.put(if (column < WIDTH / 2) BRIGHT else DARK)
        luma.flip()
        val chroma = ByteBuffer.allocateDirect(WIDTH * HEIGHT / 2)
        repeat(WIDTH * HEIGHT / 2) { chroma.put(NEUTRAL) }
        chroma.flip()
        return listOf(luma, chroma)
    }

    private fun lumaSides(frame: VideoFrame): Pair<Double, Double>? {
        val bitmap = Bitmap.createBitmap(frame.width, frame.height, Bitmap.Config.ARGB_8888)
        if (!frame.copyInto(bitmap)) return null
        val row = IntArray(bitmap.width)
        var left = 0.0
        var right = 0.0
        for (y in 0 until bitmap.height step SAMPLE_ROWS) {
            bitmap.getPixels(row, 0, bitmap.width, 0, y, bitmap.width, 1)
            for (x in row.indices) {
                val luma = Color.red(row[x]) * 0.299 + Color.green(row[x]) * 0.587 + Color.blue(row[x]) * 0.114
                if (x < bitmap.width / 2) left += luma else right += luma
            }
        }
        return left to right
    }

    @Test
    fun twoSyntheticPhonesExchangeThirtyFramesAndOneHundredAudioPieces() = runBlocking<Unit> {
        val scope = CoroutineScope(Dispatchers.Default)
        val a = Phone.register(account(0), MediaOptions.Synthetic)
        val b = Phone.register(account(1), MediaOptions.Synthetic)
        try {
            val audioA = AtomicInteger()
            val audioB = AtomicInteger()
            a.onAudio = { _, _ -> audioA.incrementAndGet() }
            b.onAudio = { _, _ -> audioB.incrementAndGet() }

            val callA = a.startCall(users[1].first, video = true)
            val callB = withTimeout(CALL_MS) { b.incomingCalls.first() }
            callB.answer(video = true)
            withTimeout(CALL_MS) { callA.awaitConnected() }

            suspend fun frames(call: Call): Pair<Int, Int> {
                var count = 0
                var distinct = 0
                call.videoFrames.first { frame ->
                    assertEquals(WIDTH, frame.width)
                    assertEquals(HEIGHT, frame.height)
                    count++
                    if (distinct == 0) distinct = distinctPixels(frame) ?: 0
                    count >= FRAMES
                }
                return count to distinct
            }

            val seenA = scope.async { withTimeout(CALL_MS) { frames(callA) } }
            val seenB = scope.async { withTimeout(CALL_MS) { frames(callB) } }
            val (countA, distinctA) = seenA.await()
            val (countB, distinctB) = seenB.await()
            withTimeout(CALL_MS) {
                while (audioA.get() < AUDIO_PIECES || audioB.get() < AUDIO_PIECES) delay(POLL_MS)
            }

            assertEquals(FRAMES, countA)
            assertEquals(FRAMES, countB)
            assertTrue("distinct pixel values on A: $distinctA", distinctA > DISTINCT)
            assertTrue("distinct pixel values on B: $distinctB", distinctB > DISTINCT)
            callA.hangUp()
            withTimeout(CALL_MS) { callA.awaitEnded() }
        } finally {
            scope.cancel()
            a.stop()
            b.stop()
        }
    }

    @Test
    fun anAutomaticPhoneCallsTheEchoWithItsCameraAndMicrophone() = runBlocking<Unit> {
        val manager = context.packageManager
        assumeTrue("this emulator has no camera", manager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY))
        val phone = Phone.register(account(0), MediaOptions.Automatic, context)
        try {
            assertEquals(emptyList<String>(), phone.missingPermissions())
            val call = phone.startCall("9001", video = true)
            withTimeout(CALL_MS) { call.awaitConnected() }
            var stats: CallStats? = null
            withTimeout(CALL_MS) {
                while (true) {
                    stats = call.stats()
                    val seen = stats
                    if (seen != null && seen.videoFramesEncoded > ECHO_FRAMES && seen.videoFramesDecoded > ECHO_FRAMES) break
                    delay(POLL_MS)
                }
            }
            call.hangUp()
            withTimeout(CALL_MS) { call.awaitEnded() }
        } finally {
            phone.stop()
        }
    }

    @Test
    fun aCustomPictureWithABrightLeftHalfReachesThePeerWithABrighterLeftHalf() = runBlocking<Unit> {
        val scope = CoroutineScope(Dispatchers.Default)
        val sender = Phone.register(account(0), MediaOptions.Custom)
        val receiver = Phone.register(account(1), MediaOptions.Synthetic)
        try {
            val callA = sender.startCall(users[1].first, video = true)
            val callB = withTimeout(CALL_MS) { receiver.incomingCalls.first() }
            callB.answer(video = true)
            withTimeout(CALL_MS) { callA.awaitConnected() }

            val brighter = CompletableDeferred<Pair<Double, Double>>()
            scope.launch {
                callB.videoFrames.collect { frame ->
                    val sides = lumaSides(frame)
                    if (sides != null && sides.first > sides.second + MARGIN) brighter.complete(sides)
                }
            }
            val planes = halfBrightNv21()
            repeat(PUSH_SECONDS * PUSH_PER_SECOND) {
                sender.pushVideo(PixelFormat.Nv21, WIDTH, HEIGHT, 0, planes, listOf(WIDTH, WIDTH))
                delay(1000L / PUSH_PER_SECOND)
            }
            // The picture is still sent while the test waits for the peer to decode one.
            val sides = withTimeout(CALL_MS) {
                var found: Pair<Double, Double>? = null
                while (found == null) {
                    sender.pushVideo(PixelFormat.Nv21, WIDTH, HEIGHT, 0, planes, listOf(WIDTH, WIDTH))
                    found = if (brighter.isCompleted) brighter.await() else null
                    delay(1000L / PUSH_PER_SECOND)
                }
                found
            }
            assertTrue("left ${sides.first} right ${sides.second}", sides.first > sides.second + MARGIN)
            callA.hangUp()
            withTimeout(CALL_MS) { callA.awaitEnded() }
        } finally {
            scope.cancel()
            sender.stop()
            receiver.stop()
        }
    }

    private companion object {
        const val WIDTH = 640
        const val HEIGHT = 480
        const val FRAMES = 30
        const val AUDIO_PIECES = 100
        const val DISTINCT = 50
        const val ECHO_FRAMES = 15
        const val CALL_MS = 30_000L
        const val POLL_MS = 100L
        const val PUSH_PER_SECOND = 15
        const val PUSH_SECONDS = 2
        const val SAMPLE_ROWS = 16
        const val MARGIN = 10.0
        const val BRIGHT: Byte = 235.toByte()
        const val DARK: Byte = 16
        const val NEUTRAL: Byte = 128.toByte()
    }
}
