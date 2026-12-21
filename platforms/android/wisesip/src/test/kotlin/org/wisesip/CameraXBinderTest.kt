package org.wisesip

import androidx.camera.lifecycle.JvmCameraX
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Before
import org.junit.Test
import org.wisesip.media.CameraDriver
import org.wisesip.media.CameraPreview
import org.wisesip.media.CameraXBinder
import org.wisesip.media.CameraXProvider
import org.wisesip.media.CameraXSource

/** What the binder that the SDK uses asks of CameraX, on CameraX's own repository ([JvmCameraX]). */
class CameraXBinderTest {
    private class Capture(var lens: CameraFacing = CameraFacing.Front) : CameraDriver {
        override fun start() = true
        override fun stop() = Unit
        override fun reclaim() = Unit
        override fun setFacing(facing: CameraFacing) = Unit
    }

    private class Screen(val name: String, override val camera: CameraDriver?) : CameraPreview {
        override fun onShown(shown: Boolean) = Unit
    }

    private val x = JvmCameraX()
    private val refused = HashSet<String>()
    private val provider = JvmProvider(x, refused)
    private val asked = ArrayList<(CameraXProvider<String>?) -> Unit>()
    private val binder = CameraXBinder(
        object : CameraXSource<Capture, Screen, String> {
            override fun provider(capture: Capture, then: (CameraXProvider<String>?) -> Unit) {
                asked += then
            }
            override fun facing(capture: Capture) = capture.lens
            override fun analysis(capture: Capture) = "pictures"
            override fun preview(preview: Screen) = preview.name
        },
    )
    private val capture = Capture()
    private val logger = java.util.logging.Logger.getLogger("WiseSip")

    @Before
    fun quiet() {
        logger.useParentHandlers = false
    }

    @After
    fun loud() {
        logger.useParentHandlers = true
    }

    private fun ready() {
        binder.whenReady(capture) {}
        asked.removeAt(0)(provider)
    }

    /** The calls of CameraX that [act] makes. */
    private fun calls(act: () -> Unit): List<String> {
        provider.calls.clear()
        act()
        return provider.calls.toList()
    }

    @Test
    fun theProviderIsAskedForUntilThereIsOneAndNothingIsDoneWithoutIt() {
        val ran = ArrayList<Int>()
        assertEquals(false, binder.open(capture))
        binder.closeAll()
        binder.whenReady(capture) { ran += 1 }
        binder.whenReady(capture) { ran += 2 }
        asked.removeAt(0)(null)
        assertEquals("there is none", emptyList<Int>(), ran)
        binder.whenReady(capture) { ran += 3 }
        assertEquals(2, asked.size)
        asked.toList().forEach { it(provider) }
        assertEquals(listOf(2, 3), ran)
        binder.whenReady(capture) { ran += 4 }
        assertEquals("at once, with no question", listOf(2, 3, 4) to 2, ran to asked.size)
        assertEquals(emptyList<String>(), provider.calls)
    }

    @Test
    fun openingAndClosingTakeEverythingOffTheCameraAlsoTheAppsOwn() {
        ready()
        for (again in listOf(false, true)) {
            x.owner().bind("app")
            val calls = calls { assertEquals(true, binder.open(capture)) }
            assertEquals(listOf("unbindAll") + listOfNotNull("destroy".takeIf { again }) + "bind pictures Front", calls)
            assertEquals(setOf("pictures"), x.bound())
        }
        x.owner().bind("app")
        assertEquals(listOf("unbindAll", "destroy"), calls { binder.closeAll() })
        assertEquals(emptySet<String>(), x.bound())
        x.owner().bind("app")
        assertEquals("closed already", listOf("unbindAll"), calls { binder.closeAll() })
        assertEquals(emptySet<String>(), x.bound())
    }

    @Test
    fun aPreviewGoesWithTheOpenCaptureAndItsCameraAndNowhereElse() {
        ready()
        val screen = Screen("preview", capture)
        assertEquals("closed", listOf<String>() to false, calls { assertEquals(false, binder.show(screen)) } to ("preview" in x.bound()))
        capture.lens = CameraFacing.Back
        binder.open(capture)
        capture.lens = CameraFacing.Front // until it is turned, it has the camera that is open
        assertEquals(listOf("bind preview Back"), calls { assertEquals(true, binder.show(screen)) })
        assertEquals(setOf("pictures", "preview"), x.on())
        assertEquals(listOf("unbind preview"), calls { binder.hide(screen) })
        assertEquals(setOf("pictures"), x.on())
        assertEquals("hidden already", emptyList<String>(), calls { binder.hide(screen) })
        binder.show(screen)
        binder.closeAll()
        assertEquals("gone with the camera", emptyList<String>(), calls { binder.hide(screen) })
    }

    @Test
    fun theOtherCameraServesADeviceThatLacksTheWantedOneAndNoneOpensNothing() {
        ready()
        for (wanted in CameraFacing.entries) for (there in CameraFacing.entries) {
            capture.lens = wanted
            provider.cameras = setOf(there)
            assertEquals("bind pictures $there", calls { assertEquals(true, binder.open(capture)) }.last())
        }
        provider.cameras = emptySet()
        assertEquals(listOf("unbindAll", "destroy"), calls { assertEquals(false, binder.open(capture)) })
        assertEquals(emptySet<String>(), x.bound())
    }

    @Test
    fun whatCameraXRefusesIsFalseAndLeavesNothingHalfOpen() {
        ready()
        for (failure in listOf(IllegalArgumentException(), IllegalStateException(), UnsupportedOperationException())) {
            provider.failure = failure
            refused += "pictures"
            assertEquals(
                "$failure", listOf("unbindAll", "bind pictures Front", "unbindAll", "destroy"),
                calls { assertEquals(false, binder.open(capture)) },
            )
            refused.clear()
            val screen = Screen("preview", capture)
            binder.open(capture)
            refused += "preview"
            assertEquals(false, binder.show(screen))
            assertEquals("a refused preview was not bound", emptyList<String>(), calls { binder.hide(screen) })
            assertEquals("$failure", setOf("pictures"), x.on())
            refused.clear()
            binder.show(screen)
            refused += "preview"
            binder.hide(screen) // does not throw
            refused.clear()
            binder.closeAll()
            assertEquals(emptySet<String>(), x.bound())
        }
    }
}
