package org.wisesip.media

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.util.Size
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageProxy
import androidx.camera.core.resolutionselector.ResolutionSelector
import androidx.camera.core.resolutionselector.ResolutionStrategy
import java.nio.Buffer
import java.nio.ByteBuffer
import org.wisesip.CameraFacing
import org.wisesip.PhoneException
import org.wisesip.PixelFormat

/**
 * The layout of a `YUV_420_888` picture's chroma planes: with a pixel stride of 1 the planes are
 * separate (I420); with 2 they are interleaved in one memory, and the layout is NV12 when the V
 * buffer starts one byte after the U buffer, else NV21. An address that is not known (null) is read
 * as NV21, which is what the camera's own pipeline writes.
 */
internal fun chromaFormat(pixelStride: Int, uAddress: Long?, vAddress: Long?): PixelFormat = when {
    pixelStride == 1 -> PixelFormat.I420
    uAddress != null && vAddress != null && vAddress == uAddress + 1 -> PixelFormat.Nv12
    else -> PixelFormat.Nv21
}

/**
 * CameraX `ImageAnalysis` (keeps only the latest picture, 640x480 wanted) pushed to [push] with the
 * picture's rotation. The front camera by default; a phone without it uses the camera it has.
 * Whether it has the camera, which all captures of the process share, is for [SharedCamera] to say.
 */
internal class CameraCapture(
    val context: Context,
    private val push: PictureSink,
) : CameraDriver {
    val main = Handler(Looper.getMainLooper())

    @Volatile
    var facing = CameraFacing.Front
        private set

    private val runs = CameraRuns()

    override fun start(): Boolean {
        val begun = runs.begin()
        main.post {
            runs.started(begun)
            ProcessCamera.shared.start(this)
        }
        return true
    }

    override fun stop() {
        runs.end() // now, also for a start that the main thread has still to open the camera for
        main.post { ProcessCamera.shared.stop(this) }
    }

    override fun reclaim() {
        main.post { ProcessCamera.shared.start(this) }
    }

    override fun setFacing(facing: CameraFacing) {
        this.facing = facing
        main.post { ProcessCamera.shared.turned(this) }
    }

    /** What takes this capture's pictures; a new one, with a run of its own, for each time that the camera opens. */
    fun analysis(): ImageAnalysis {
        val pictures = Pictures(runs.open())
        return newAnalysis().also { it.setAnalyzer(pictures.opening.executor, pictures::take) }
    }

    private fun newAnalysis(): ImageAnalysis = ImageAnalysis.Builder()
        .setResolutionSelector(
            ResolutionSelector.Builder()
                .setResolutionStrategy(
                    ResolutionStrategy(Size(WIDTH, HEIGHT), ResolutionStrategy.FALLBACK_RULE_CLOSEST_HIGHER_THEN_LOWER),
                )
                .build(),
        )
        .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
        .setOutputImageFormat(ImageAnalysis.OUTPUT_IMAGE_FORMAT_YUV_420_888)
        .build()

    /** The pictures of one [opening], on its thread. */
    private inner class Pictures(val opening: CameraRuns.Opening) {
        /** The interleaved chroma. Not shared: a push of an earlier opening may still read its own. */
        private var chroma: ByteBuffer? = null

        fun take(image: ImageProxy) {
            val got = PieceOrder.next()
            image.use { if (opening.isNewest) pushImage(it, got) }
        }

        private fun pushImage(image: ImageProxy, got: Long) {
            fun push(format: PixelFormat, planes: List<ByteBuffer>, strides: List<Int>) = opening.push {
                push.take(got, format, image.width, image.height, image.imageInfo.rotationDegrees, planes, strides)
            }

            val planes = image.planes
            if (planes.size < 3) return
            val y = planes[0]
            val u = planes[1]
            val v = planes[2]
            val rows = image.height / 2
            try {
                if (u.pixelStride == 1) {
                    push(PixelFormat.I420, listOf(y.buffer, u.buffer, v.buffer), listOf(y.rowStride, u.rowStride, v.rowStride))
                    return
                }
                val format = chromaFormat(u.pixelStride, addressOf(u.buffer), addressOf(v.buffer))
                // The first plane's buffer ends one byte short of the last row; the other one has that byte.
                val (first, second) = if (format == PixelFormat.Nv12) u.buffer to v.buffer else v.buffer to u.buffer
                val stride = u.rowStride
                val interleaved = interleaved(first, second, stride * (rows - 1) + image.width)
                push(format, listOf(y.buffer, interleaved), listOf(y.rowStride, stride))
            } catch (e: PhoneException) {
                // The phone is stopping, or the Core refused one picture: the next one is tried.
                Log.d(TAG, "picture refused: ${e.error}")
            }
        }

        /** [first] followed by the last byte of [second], in a direct buffer of [size] bytes. */
        private fun interleaved(first: ByteBuffer, second: ByteBuffer, size: Int): ByteBuffer {
            val out = chroma?.takeIf { it.capacity() >= size } ?: ByteBuffer.allocateDirect(size).also { chroma = it }
            out.clear()
            val source = first.duplicate()
            source.limit(minOf(source.limit(), source.position() + size))
            out.put(source)
            if (out.position() < size && second.limit() > 0) out.put(second.get(second.limit() - 1))
            out.flip()
            return out
        }
    }

    private fun addressOf(buffer: ByteBuffer): Long? = try {
        addressField?.getLong(buffer)
    } catch (e: IllegalAccessException) {
        null
    }

    private companion object {
        const val TAG = "WiseSipCamera"
        const val WIDTH = 640
        const val HEIGHT = 480

        /** `java.nio.Buffer.address`: where a direct buffer's memory starts. Null when the runtime hides it. */
        val addressField = try {
            Buffer::class.java.getDeclaredField("address").apply { isAccessible = true }
        } catch (e: ReflectiveOperationException) {
            null
        } catch (e: RuntimeException) {
            null
        }
    }
}
