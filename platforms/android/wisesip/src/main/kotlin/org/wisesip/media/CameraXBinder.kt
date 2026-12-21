package org.wisesip.media

import org.wisesip.CameraFacing

/** CameraX's provider, as [CameraXBinder] uses it: each function is one call of CameraX and may throw as that does. */
internal interface CameraXProvider<U : Any> {
    /** A lifecycle owner, resumed until it is destroyed. */
    interface Owner<U : Any> {
        fun bind(facing: CameraFacing, useCase: U)
        fun destroy()
    }

    fun hasCamera(facing: CameraFacing): Boolean
    fun newOwner(): Owner<U>
    fun unbind(useCase: U)
    fun unbindAll()
}

/** Where [CameraXBinder] gets its provider and its use cases ([U]): [ProcessCamera], or a test's on the JVM. */
internal interface CameraXSource<C : CameraDriver, P : CameraPreview, U : Any> {
    /** Gives the process's provider, or null when there is none, now or later. */
    fun provider(capture: C, then: (CameraXProvider<U>?) -> Unit)
    fun facing(capture: C): CameraFacing
    fun analysis(capture: C): U
    fun preview(preview: P): U
}

/** Binds and unbinds for [SharedCamera]; no Android classes, so that a JVM test runs this very code. Main thread only. */
internal class CameraXBinder<C : CameraDriver, P : CameraPreview, U : Any>(
    private val source: CameraXSource<C, P, U>,
) : CameraBinder<C, P> {
    private var provider: CameraXProvider<U>? = null

    /** What the open capture and its previews are bound to, all with the same camera; null while it is closed. */
    private var owner: CameraXProvider.Owner<U>? = null
    private var facing = CameraFacing.Front

    /** The use cases of the previews that have been bound; those that are gone with their owner are replaced. */
    private val previews = HashMap<P, U>()

    override fun whenReady(capture: C, then: () -> Unit) {
        if (provider != null) return then()
        source.provider(capture) { given ->
            if (given != null) {
                provider = given
                then()
            }
        }
    }

    override fun open(capture: C): Boolean {
        closeAll()
        val x = provider ?: return false
        val wanted = source.facing(capture)
        val other = if (wanted == CameraFacing.Front) CameraFacing.Back else CameraFacing.Front
        facing = listOf(wanted, other).firstOrNull { x.hasCamera(it) } ?: run {
            deviceFailed("the device has no camera", null)
            return false
        }
        owner = x.newOwner()
        return bind("bind the pictures", source.analysis(capture)).also { if (!it) closeAll() }
    }

    override fun closeAll() {
        provider?.unbindAll()
        owner?.destroy()
        owner = null
        previews.clear()
    }

    override fun show(preview: P): Boolean {
        val useCase = source.preview(preview)
        return bind("bind a preview", useCase).also { if (it) previews[preview] = useCase }
    }

    override fun hide(preview: P) {
        val useCase = previews.remove(preview) ?: return
        attempt("unbind a preview") { provider?.unbind(useCase) }
    }

    private fun bind(what: String, useCase: U): Boolean {
        val open = owner ?: return false
        return attempt(what) { open.bind(facing, useCase) }
    }

    private fun attempt(what: String, step: () -> Unit): Boolean {
        val failure = try {
            step()
            return true
        } catch (e: IllegalArgumentException) {
            e
        } catch (e: IllegalStateException) {
            e
        } catch (e: UnsupportedOperationException) { // the app uses two cameras at once itself
            e
        }
        deviceFailed("the camera failed to $what", failure)
        return false
    }
}
