package org.wisesip.ui

import android.graphics.Bitmap
import android.os.Build
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.test.platform.app.InstrumentationRegistry
import java.io.ByteArrayOutputStream
import java.io.FileOutputStream
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Rule
import org.junit.Test
import org.wisesip.CallEnd
import org.wisesip.CallEndKind
import org.wisesip.CallState
import org.wisesip.Phone
import org.wisesip.preview
import org.wisesip.previewCall

/**
 * The Compose screens on an emulator, on a phone and calls of the preview core (no PBX, no media).
 * The pictures of the screens are written to /data/local/tmp/wisesip-ui (the app's own storage goes
 * away when the test app is uninstalled) and pulled to .logs/ui by scripts/sdk-stages/android.sh.
 */
class RenderTest {
    @get:Rule
    val compose = createComposeRule()

    private fun pixels(bitmap: Bitmap): IntArray {
        val out = IntArray(bitmap.width * bitmap.height)
        bitmap.getPixels(out, 0, bitmap.width, 0, 0, bitmap.width, bitmap.height)
        return out
    }

    private fun capture(name: String): IntArray {
        val bitmap = compose.onRoot().captureToImage().asAndroidBitmap()
        save(name, bitmap)
        return pixels(bitmap)
    }

    /** Writes [bitmap] as /data/local/tmp/wisesip-ui/[name].png through the shell user (API 30 and up). */
    private fun save(name: String, bitmap: Bitmap) {
        assumeTrue("saving the pictures needs API 30", Build.VERSION.SDK_INT >= 30)
        val png = ByteArrayOutputStream().also { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }.toByteArray()
        val automation = InstrumentationRegistry.getInstrumentation().uiAutomation
        automation.executeShellCommand("mkdir -p $DIR").use { java.io.FileInputStream(it.fileDescriptor).readBytes() }
        // The command is not run by a shell, so no redirection: dd reads the picture on its standard input.
        val (out, input) = automation.executeShellCommandRw("dd of=$DIR/$name.png")
        FileOutputStream(input.fileDescriptor).use { it.write(png) }
        input.close()
        out.use { stream -> java.io.FileInputStream(stream.fileDescriptor).readBytes() }
    }

    private fun assertRich(name: String, pixels: IntArray) =
        assertTrue("$name has ${pixels.toSet().size} distinct colours, want more than 50", pixels.toSet().size > 50)

    @Test
    fun callScreenRendersFourStatesThatDiffer() {
        val phone = Phone.preview()
        val states = listOf(
            "calling" to phone.previewCall(CallState.Calling, video = true),
            "active-video" to phone.previewCall(CallState.Active, video = true),
            "hold" to phone.previewCall(CallState.Active, held = true),
            "ended-declined" to phone.previewCall(CallState.Ended(CallEnd(CallEndKind.Declined, 603, "Decline", ""))),
        )
        var current by mutableStateOf(states.first().second)
        compose.setContent { CallScreen(current, phone) }
        val shots = states.map { (name, call) ->
            current = call
            compose.waitForIdle()
            name to capture("android-callscreen-$name")
        }
        shots.forEach { (name, pixels) -> assertRich(name, pixels) }
        for (i in shots.indices) for (j in i + 1 until shots.size) {
            assertTrue("${shots[i].first} and ${shots[j].first} are the same picture", !shots[i].second.contentEquals(shots[j].second))
        }
    }

    @Test
    fun incomingScreenOffersVideoAnswerOnlyWithVideo() {
        val phone = Phone.preview()
        val withVideo = phone.previewCall(CallState.Incoming, video = true, remote = "2003")
        val audioOnly = phone.previewCall(CallState.Incoming, video = false, remote = "2003")
        var current by mutableStateOf(withVideo)
        compose.setContent { IncomingCallScreen(current) }
        compose.waitForIdle()
        compose.onNodeWithContentDescription("Answer with video").assertExists()
        compose.onNodeWithContentDescription("Answer").assertExists()
        compose.onNodeWithContentDescription("Decline").assertExists()
        val video = capture("android-incoming-video")
        current = audioOnly
        compose.waitForIdle()
        compose.onNodeWithContentDescription("Answer with video").assertDoesNotExist()
        compose.onNodeWithContentDescription("Answer").assertExists()
        val audio = capture("android-incoming-audio")
        assertTrue("the two incoming screens are the same picture", !video.contentEquals(audio))
    }

    @Test
    fun theButtonsReachTheCore() {
        val commands = java.util.concurrent.CopyOnWriteArrayList<String>()
        val phone = Phone.preview { commands += it }
        val call = phone.previewCall(CallState.Active, video = true)
        var current by mutableStateOf(call)
        compose.setContent { CallScreen(current, phone) }
        compose.waitForIdle()
        compose.onNodeWithContentDescription("Mute").performClick()
        compose.onNodeWithContentDescription("Stop video").performClick()
        compose.onNodeWithContentDescription("Hold").performClick()
        compose.onNodeWithContentDescription("Keypad").performClick()
        compose.onNodeWithContentDescription("Key 5").performClick()
        compose.onNodeWithContentDescription("End").performClick()
        assertEquals(
            listOf("setMuted true", "setCameraEnabled false", "hold ${call.id}", "dtmf ${call.id} 5", "hangUp ${call.id}"),
            commands.toList(),
        )

        val held = phone.previewCall(CallState.Active, held = true)
        commands.clear()
        // The held call reads "Resume" and a tap resumes it.
        current = held
        compose.waitForIdle()
        compose.onNodeWithContentDescription("Resume").performClick()
        assertEquals(listOf("resume ${held.id}"), commands.toList())
    }

    private companion object {
        const val DIR = "/data/local/tmp/wisesip-ui"
    }
}
