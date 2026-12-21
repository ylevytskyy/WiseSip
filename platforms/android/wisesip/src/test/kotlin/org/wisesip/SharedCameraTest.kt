package org.wisesip

import androidx.camera.lifecycle.JvmCameraX
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.wisesip.media.CameraBinder
import org.wisesip.media.CameraDriver
import org.wisesip.media.CameraPreview
import org.wisesip.media.CameraXBinder
import org.wisesip.media.CameraXProvider
import org.wisesip.media.CameraXSource
import org.wisesip.media.SharedCamera

/** CameraX's provider on [x]: use cases are names, and those in [refused] cannot be bound. */
internal class JvmProvider(private val x: JvmCameraX, private val refused: Set<String>) : CameraXProvider<String> {
    val calls = ArrayList<String>()
    var cameras = setOf(CameraFacing.Front, CameraFacing.Back)

    /** What CameraX throws for what it refuses. */
    var failure: RuntimeException = IllegalArgumentException("refused")

    override fun hasCamera(facing: CameraFacing) = facing in cameras

    override fun newOwner() = object : CameraXProvider.Owner<String> {
        private val owner = x.owner()

        override fun bind(facing: CameraFacing, useCase: String) {
            calls += "bind $useCase $facing"
            if (useCase in refused) throw failure
            owner.bind(useCase)
        }

        override fun destroy() {
            calls += "destroy"
            owner.destroy()
        }
    }

    override fun unbind(useCase: String) {
        calls += "unbind $useCase"
        if (useCase in refused) throw failure
        x.unbind(useCase)
    }

    override fun unbindAll() {
        calls += "unbindAll"
        x.unbindAll()
    }
}

/**
 * Who has the one camera of the process ([SharedCamera]), on CameraX's own rule of which use cases are active
 * ([JvmCameraX]). What opens a real camera is not here.
 */
class SharedCameraTest {
    private class Capture(val name: String) : CameraDriver {
        override fun start() = true
        override fun stop() = Unit
        override fun reclaim() = Unit
        override fun setFacing(facing: CameraFacing) = Unit
    }

    private class Screen(val name: String, override val camera: Capture?) : CameraPreview {
        var shown = false
        override fun onShown(shown: Boolean) {
            this.shown = shown
        }
    }

    /** The real [CameraXBinder] on the JVM's CameraX; the app uses the same [x] itself. */
    private class Process(prompt: Boolean = true) : CameraBinder<Capture, Screen>, CameraXSource<Capture, Screen, String> {
        val x = JvmCameraX()
        private val binder = CameraXBinder(this)
        val camera = SharedCamera(this)

        /** Whether CameraX's provider is there at once; otherwise who waits for it is in [waiting], for [deliver]. */
        var prompt = prompt
        private val waiting = ArrayList<() -> Unit>()

        /** The provider has come, without which the SDK has opened nothing and can unbind nothing. */
        var isReady = false
            private set

        /** Names that cannot be bound: there is no camera, or it takes no more use cases. */
        val refused = HashSet<String>()

        val on: Set<String> get() = x.on()

        override fun whenReady(capture: Capture, then: () -> Unit) {
            val ready = { isReady = true; binder.whenReady(capture, then) }
            if (prompt) ready() else waiting += ready
        }

        fun deliver(newestFirst: Boolean = false) {
            if (waiting.isNotEmpty()) waiting.removeAt(if (newestFirst) waiting.size - 1 else 0)()
        }

        override fun open(capture: Capture) = binder.open(capture)
        override fun closeAll() = binder.closeAll()
        override fun show(preview: Screen) = binder.show(preview)
        override fun hide(preview: Screen) = binder.hide(preview)

        override fun provider(capture: Capture, then: (CameraXProvider<String>?) -> Unit) = then(JvmProvider(x, refused))
        override fun facing(capture: Capture) = CameraFacing.Front
        override fun analysis(capture: Capture) = capture.name
        override fun preview(preview: Screen) = preview.name

        fun appBinds() = x.owner().bind("app")
    }

    private val a = Capture("A")
    private val b = Capture("B")
    private val ofA = Screen("preview of A", a)
    private val ofA2 = Screen("second preview of A", a)
    private val ofB = Screen("preview of B", b)

    @Test
    fun afterAStopNothingIsOnWheneverThePreviewCameAlsoWhatTheAppBoundItself() {
        val orders = mapOf<String, (Process) -> Unit>(
            "before" to { it.camera.add(ofA); it.camera.start(a) },
            "after" to { it.camera.start(a); it.camera.add(ofA) },
            "two, before and after" to { it.camera.add(ofA); it.camera.start(a); it.camera.add(ofA2) },
            "a new screen" to { it.camera.start(a); it.camera.add(ofA); it.camera.remove(ofA); it.camera.add(ofA2) },
            "a new screen before the old one goes" to { it.camera.start(a); it.camera.add(ofA); it.camera.add(ofA2); it.camera.remove(ofA) },
            "the other camera" to { it.camera.start(a); it.camera.add(ofA); it.camera.turned(a) },
            "the app's" to { it.camera.start(a); it.appBinds() },
            "the app's and a preview" to { it.camera.start(a); it.appBinds(); it.camera.add(ofA) },
            "stopped and started again" to { it.camera.start(a); it.camera.add(ofA); it.camera.stop(a); it.camera.start(a) },
        )
        for ((order, begin) in orders) {
            val process = Process()
            begin(process)
            assertTrue("$order: ${process.on}", process.on.isNotEmpty())
            process.camera.stop(a)
            assertEquals(order, emptySet<String>(), process.on)
            // Nor does a screen that comes now, or goes.
            process.camera.add(ofB)
            process.camera.remove(ofA)
            process.camera.add(ofA)
            assertEquals("$order, a preview after the stop", emptySet<String>(), process.on)
        }
    }

    @Test
    fun aPreviewIsShownBesideTheCaptureWhichGoesOnWhicheverCameFirst() {
        for (first in listOf(true, false)) {
            val process = Process()
            if (first) process.camera.add(ofA)
            process.camera.start(a)
            if (!first) process.camera.add(ofA)
            assertEquals("the preview first: $first", setOf("A", "preview of A"), process.on)
            process.camera.turned(a)
            assertEquals(setOf("A", "preview of A"), process.on)
            process.camera.remove(ofA)
            assertEquals(setOf("A"), process.on)
        }
    }

    @Test
    fun aPreviewNeverOpensTheCameraAlsoWhenItsProviderComesLate() {
        val process = Process(prompt = false)
        process.camera.add(ofA)
        process.camera.start(a)
        process.camera.stop(a)
        process.camera.remove(ofA)
        process.camera.add(ofA2)
        repeat(3) { process.deliver() }
        assertEquals(emptySet<String>(), process.on)
        process.prompt = true
        process.camera.add(Screen("a preview of a phone with no camera", null))
        process.camera.start(b)
        assertEquals("only B's own screens show its camera", setOf("B"), process.on)
    }

    @Test
    fun aStopOfAnotherPhoneLeavesTheNewestPhonesCameraAndItsPreviewOn() {
        val process = Process()
        process.camera.start(a)
        process.camera.add(ofA)
        process.camera.start(b)
        process.camera.add(ofB)
        assertEquals(setOf("B", "preview of B"), process.on)
        process.camera.turned(a)
        assertEquals("the other camera of a phone that has lost it", setOf("B", "preview of B"), process.on)
        process.camera.stop(a)
        assertEquals(setOf("B", "preview of B"), process.on)
        process.camera.stop(b)
        assertEquals(emptySet<String>(), process.on)
    }

    @Test
    fun theCameraStaysOffForAnOlderPhoneUntilItIsStartedOrTurnedAgain() {
        for (again in listOf("start", "turn")) {
            val process = Process()
            process.camera.start(a)
            process.camera.add(ofA)
            process.camera.start(b)
            process.camera.stop(b)
            process.camera.add(ofA2)
            assertEquals("B's camera was switched off", emptySet<String>(), process.on)
            if (again == "start") process.camera.start(a) else process.camera.turned(a)
            assertEquals(again, setOf("A", "preview of A", "second preview of A"), process.on)
            process.camera.stop(a)
            assertEquals(emptySet<String>(), process.on)
        }
    }

    @Test
    fun aProviderThatComesLateNeverTakesTheCameraFromAPhoneThatStartedLater() {
        val process = Process(prompt = false)
        process.camera.start(a)
        process.camera.start(b)
        process.deliver(newestFirst = true)
        process.camera.add(ofB)
        process.deliver()
        assertEquals(setOf("B", "preview of B"), process.on)
        process.camera.stop(b)
        assertEquals(emptySet<String>(), process.on)

        // Turned while it waits for its provider, which is the same thing that a turn needs.
        val waiting = Process(prompt = false)
        waiting.camera.start(a)
        waiting.camera.turned(a)
        assertEquals(emptySet<String>(), waiting.on)

        // A phone that stops before its provider comes takes nothing from the one that runs.
        val other = Process()
        other.camera.start(a)
        other.prompt = false
        other.camera.start(b)
        other.camera.turned(a)
        other.camera.stop(b)
        other.deliver()
        assertEquals(setOf("A"), other.on)
        // One that still waits takes it, also after the running one was turned.
        other.camera.start(b)
        other.camera.turned(a)
        other.deliver()
        assertEquals(setOf("B"), other.on)
    }

    @Test
    fun aStartThatWasPassedOverWhileItWaitedForItsProviderStaysSoAlsoAfterAnOlderPhoneWasTurned() {
        val process = Process()
        val c = Capture("C")
        process.camera.start(a)
        process.prompt = false
        process.camera.start(c)
        process.prompt = true
        process.camera.start(b)
        process.camera.stop(b)
        process.camera.turned(a)
        process.deliver()
        assertEquals(setOf("A"), process.on)
        process.camera.stop(a)
        assertEquals(emptySet<String>(), process.on)
        process.camera.turned(c)
        assertEquals(setOf("C"), process.on)
    }

    @Test
    fun aStopAndAQuickStartWhileTheProviderIsOnItsWayOpenTheCameraOnceAndFollowTheNewest() {
        val process = Process(prompt = false)
        process.camera.start(a)
        process.camera.stop(a)
        process.camera.start(a)
        process.camera.add(ofA)
        process.deliver()
        assertEquals(setOf("A", "preview of A"), process.on)
        process.appBinds()
        process.deliver() // of the first start: it must not open it all again
        assertEquals(setOf("A", "preview of A", "app"), process.x.bound())
        process.camera.stop(a)
        assertEquals(emptySet<String>(), process.on)
    }

    @Test
    fun aCameraThatCannotBeOpenedShowsNothingAndOnePreviewThatCannotIsTriedWhenAnotherGoes() {
        val process = Process()
        process.refused += listOf("B", "second preview of A")
        process.camera.start(a)
        process.camera.add(ofA)
        process.camera.add(ofA2)
        assertEquals(setOf("A", "preview of A"), process.on)
        assertEquals(listOf(true, false), listOf(ofA.shown, ofA2.shown))
        process.refused -= "second preview of A"
        process.camera.remove(ofA)
        assertEquals(setOf("A", "second preview of A"), process.on)
        process.camera.add(ofB)
        process.camera.start(b)
        assertEquals("B has taken it and cannot open it", emptySet<String>(), process.on)
        assertEquals(listOf(false, false), listOf(ofA2.shown, ofB.shown))
        process.refused -= "B"
        process.camera.turned(b)
        assertEquals(setOf("B", "preview of B"), process.on)
        assertEquals(listOf(false, true), listOf(ofA2.shown, ofB.shown))
    }

    /** The steps of [whateverHappensInWhateverOrderTheCameraFollowsTheRule]. */
    private val steps = listOf(
        "start A", "start B", "stop A", "stop B", "turn A", "turn B", "show A", "show A2", "show B", "hide A", "hide B",
        "the app binds", "provider, oldest first", "provider, newest first", "provider from now on",
    )

    /** Runs [order] and checks, after each step, what does not depend on how [SharedCamera] does it. */
    private fun check(order: List<Int>) {
        val process = Process(prompt = false)
        val captures = mapOf("A" to a, "B" to b)
        val started = HashMap<String, Int>()
        val screens = LinkedHashSet<Screen>()
        var appIn = false
        for ((number, step) in order.withIndex()) {
            val before = process.x.bound().firstOrNull { it in captures }
            val what = steps[step]
            val name = what.substringAfter(' ')
            when (what.substringBefore(' ')) {
                "start" -> { started[name] = number; process.camera.start(captures.getValue(name)) }
                "stop" -> { started -= name; process.camera.stop(captures.getValue(name)) }
                "turn" -> process.camera.turned(captures.getValue(name))
                "show" -> mapOf("A" to ofA, "A2" to ofA2, "B" to ofB).getValue(name).let {
                    if (screens.add(it)) {
                        it.shown = false
                        process.camera.add(it)
                    }
                }
                "hide" -> (if (name == "A") ofA else ofB).let { if (screens.remove(it)) process.camera.remove(it) }
                "the" -> { process.appBinds(); appIn = true }
                else -> if ("now" in what) process.prompt = true else process.deliver("newest" in what)
            }
            val bound = process.x.bound()
            val now = bound.filter { it in captures }
            fun wrong(why: String): Nothing =
                throw AssertionError("$why: ${order.take(number + 1).map { steps[it] }}: bound $bound, on ${process.on}")
            if (now.size > 1) wrong("two captures")
            val holder = now.singleOrNull()
            if (holder != null && holder !in started) wrong("a capture that is not wanted")
            // A preview is there exactly when its own capture is, and stops no other.
            val shown = screens.filter { it.camera?.name == holder }.map { it.name }
            if (bound - setOf("app") != setOfNotNull(holder) + shown) wrong("the previews")
            for (screen in screens) if (screen.shown != (screen.name in bound)) wrong("what ${screen.name} was told")
            if (what.startsWith("stop")) {
                if (before != null && before != name) {
                    if (holder != before) wrong("a stop of $name turned $before's camera off")
                } else if (bound - setOfNotNull("app".takeIf { !process.isReady }) != emptySet<String>()) {
                    wrong("the camera is on after the stop")
                }
                if (bound.isEmpty()) appIn = false
            } else if (before != null && holder != before) {
                if (holder == null || started.getValue(holder) < started.getValue(before)) wrong("$before lost its camera")
            }
            if (before == null && holder != null && what.substringBefore(' ') !in listOf("start", "turn", "provider,")) wrong("opened")
            if (what.startsWith("start") && process.prompt && holder != name) wrong("the newest has not got it")
            if ("app" !in bound) appIn = false
            if (!appIn && process.on != bound) wrong("something is suspended")
        }
    }

    @Test
    fun whateverHappensInWhateverOrderTheCameraFollowsTheRule() {
        var orders = 0
        fun all(order: List<Int>, length: Int) {
            if (order.size == length) {
                check(order)
                orders++
            } else {
                steps.indices.forEach { all(order + it, length) }
            }
        }
        all(emptyList(), 4)
        // The same when CameraX is ready from the beginning, where more can happen.
        val ready = steps.indexOf("provider from now on")
        all(listOf(ready), 5)
        repeat(30_000) { seed ->
            val random = java.util.Random(seed.toLong())
            check(List(if (seed % 2 == 0) 12 else 40) { random.nextInt(steps.size) })
            orders++
        }
        println("CAMERA orders=$orders")
    }
}
