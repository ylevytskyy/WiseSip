package org.wisesip.media

/** The picture of [camera] on a screen. */
internal interface CameraPreview {
    /** The driver whose picture it is, and no other's; null for a phone that has no camera. */
    val camera: CameraDriver?

    /** Told when it begins or ends to show the camera, but not at its own end. */
    fun onShown(shown: Boolean)
}

/** What [SharedCamera] has CameraX do: [CameraXBinder], or a stand-in of a test. Nothing here throws. */
internal interface CameraBinder<C : CameraDriver, P : CameraPreview> {
    /** Runs [then] once CameraX can be used for [capture]: at once when it can already, else later; never when it cannot be had. */
    fun whenReady(capture: C, then: () -> Unit)

    /** [closeAll], then opens the camera for [capture]; false when it cannot be opened. */
    fun open(capture: C): Boolean

    /** Takes everything in the process off the camera, also what the app has bound itself. */
    fun closeAll()

    /**
     * Binds [preview] beside the open capture: to the same lifecycle owner, as CameraX has one owner active at a time
     * and would suspend the capture for a preview of another. False when the camera takes no more.
     */
    fun show(preview: P): Boolean
    fun hide(preview: P)
}

/**
 * Who has the one camera of the process: CameraX's provider is the process's, and so are its use cases. Main thread only.
 *
 * - The capture that started last gets the camera, and all others lose it. A provider that comes late, or a change to
 *   the other camera, never takes it from one that started later.
 * - Whoever stops leaves the camera of another capture alone. Otherwise, with no capture open or its own, everything
 *   goes off the camera, also what the app has bound itself.
 * - A capture that has lost the camera does not get it back when the other one stops, which the user may just have
 *   switched off: it is started, or turned to the other camera, again.
 * - A preview only ever goes with its own open capture. It comes and goes as that opens and closes, and opens nothing.
 */
internal class SharedCamera<C : CameraDriver, P : CameraPreview>(private val binder: CameraBinder<C, P>) {
    /** The captures that are wanted, each with the number of its start. */
    private val starts = HashMap<C, Long>()
    private var newestStart = 0L

    /** The highest number of a start that has got the camera: no lower one takes it from now on. */
    private var served = 0L

    /** The capture that has the camera. */
    private var holder: C? = null
    private val previews = LinkedHashSet<P>()
    private val shown = HashSet<P>()

    fun start(capture: C) {
        starts[capture] = ++newestStart
        if (holder === capture) served = newestStart
        binder.whenReady(capture) {
            // A stop, or a later start of any capture, may have come first.
            val start = starts[capture] ?: 0L
            if (start > served) open(capture, start)
        }
    }

    fun stop(capture: C) {
        starts -= capture
        if (holder != null && holder !== capture) return
        close()
        binder.closeAll()
    }

    /** [capture] wants the other camera. One whose start still waits for the provider gets it when it opens. */
    fun turned(capture: C) {
        val start = starts[capture] ?: return
        if (holder === capture || (holder == null && start <= served)) open(capture, start)
    }

    fun add(preview: P) {
        previews += preview
        show()
    }

    fun remove(preview: P) {
        previews -= preview
        if (!shown.remove(preview)) return
        binder.hide(preview)
        show() // one that the camera could not take beside it
    }

    private fun open(capture: C, start: Long) {
        served = maxOf(served, start)
        close()
        if (!binder.open(capture)) return
        holder = capture
        show()
    }

    private fun close() {
        holder = null
        shown.toList().also { shown.clear() }.forEach { it.onShown(false) }
    }

    private fun show() {
        val open = holder ?: return
        for (preview in previews) {
            if (preview.camera === open && preview !in shown && binder.show(preview)) {
                shown += preview
                preview.onShown(true)
            }
        }
    }
}
