package org.wisesip.media

import android.util.Log
import androidx.camera.core.CameraSelector
import androidx.camera.core.Preview
import androidx.camera.core.UseCase
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import org.wisesip.CameraFacing
import org.wisesip.Phone

/** A preview on the surfaces that [surfaces] gives. */
internal class ScreenPreview(
    override val camera: CameraDriver?,
    val surfaces: Preview.SurfaceProvider,
    private val told: (Boolean) -> Unit,
) : CameraPreview {
    override fun onShown(shown: Boolean) = told(shown)
}

/**
 * Shows this phone's camera on [surfaces] whenever the SDK has it open, and tells [onShown] when that begins and ends,
 * until what this returns is closed. It never opens the camera. Main thread only. Only for surfaces that come at once:
 * the preview shares its camera session with the pictures that are sent, and one that waits for its surface can hold them up.
 */
internal fun Phone.showCamera(surfaces: Preview.SurfaceProvider, onShown: (Boolean) -> Unit): AutoCloseable {
    val preview = ScreenPreview(camera, surfaces, onShown)
    ProcessCamera.shared.add(preview)
    return AutoCloseable { ProcessCamera.shared.remove(preview) }
}

/**
 * The process's camera, as its CameraX provider is the process's. Main thread only. Who has it is for [SharedCamera] to
 * say, and what is bound for [CameraXBinder]: this only hands their calls on to CameraX.
 */
internal object ProcessCamera : CameraXSource<CameraCapture, ScreenPreview, UseCase> {
    val shared = SharedCamera(CameraXBinder(this))

    override fun provider(capture: CameraCapture, then: (CameraXProvider<UseCase>?) -> Unit) {
        val future = ProcessCameraProvider.getInstance(capture.context)
        future.addListener(
            {
                val given = try {
                    hidingInterrupt { future.get() } // done, but it throws when the flag is set
                } catch (e: java.util.concurrent.ExecutionException) {
                    Log.w("WiseSipCamera", "no camera provider: $e")
                    null
                }
                then(given?.let(::Provider))
            },
            capture.main::post,
        )
    }

    override fun facing(capture: CameraCapture) = capture.facing

    override fun analysis(capture: CameraCapture): UseCase = capture.analysis()

    override fun preview(preview: ScreenPreview): UseCase =
        Preview.Builder().build().also { it.surfaceProvider = preview.surfaces }

    private class Provider(private val provider: ProcessCameraProvider) : CameraXProvider<UseCase> {
        override fun hasCamera(facing: CameraFacing) = provider.hasCamera(selector(facing))

        override fun newOwner(): CameraXProvider.Owner<UseCase> = Owner()

        override fun unbind(useCase: UseCase) = provider.unbind(useCase)

        override fun unbindAll() = provider.unbindAll()

        private fun selector(facing: CameraFacing) = CameraSelector.Builder().requireLensFacing(
            if (facing == CameraFacing.Front) CameraSelector.LENS_FACING_FRONT else CameraSelector.LENS_FACING_BACK,
        ).build()

        private inner class Owner : CameraXProvider.Owner<UseCase>, LifecycleOwner {
            private val registry = LifecycleRegistry(this).also { it.currentState = Lifecycle.State.RESUMED }
            override val lifecycle: Lifecycle get() = registry

            override fun bind(facing: CameraFacing, useCase: UseCase) {
                provider.bindToLifecycle(this, selector(facing), useCase)
            }

            override fun destroy() {
                registry.currentState = Lifecycle.State.DESTROYED
            }
        }
    }
}
