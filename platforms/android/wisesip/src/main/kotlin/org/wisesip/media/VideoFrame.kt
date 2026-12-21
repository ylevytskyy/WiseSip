package org.wisesip.media

import android.graphics.Bitmap
import java.nio.ByteBuffer
import java.nio.ByteOrder
import org.wisesip.PixelFormat
import org.wisesip.internal.Native

/**
 * One picture of the remote video. It owns a retained frame of the Core until [close]; the call
 * closes the frames it emits when the next one arrives or the call ends, so copy a frame while you
 * handle it (a copy of a closed frame returns false).
 */
class VideoFrame private constructor(private var handle: Long, val width: Int, val height: Int) : AutoCloseable {
    private var rgba: ByteBuffer? = null

    /**
     * Copies the picture into [bitmap], which must be a mutable ARGB_8888 bitmap of [width] by [height].
     * Returns false when the frame has been closed. Safe to call from any thread.
     */
    @Synchronized
    fun copyInto(bitmap: Bitmap): Boolean {
        require(bitmap.config == Bitmap.Config.ARGB_8888 && bitmap.width == width && bitmap.height == height) {
            "the bitmap must be ARGB_8888 and ${width}x$height"
        }
        if (handle == 0L) return false
        val buffer = rgba ?: ByteBuffer.allocateDirect(width * height * BYTES_PER_PIXEL)
            .order(ByteOrder.nativeOrder()).also { rgba = it }
        if (Native.frameCopy(handle, PixelFormat.Rgba.code, buffer, width * BYTES_PER_PIXEL) != 0) return false
        buffer.rewind()
        bitmap.copyPixelsFromBuffer(buffer)
        return true
    }

    @Synchronized
    override fun close() {
        if (handle == 0L) return
        Native.frameRelease(handle)
        handle = 0L
        rgba = null
    }

    internal companion object {
        private const val BYTES_PER_PIXEL = 4

        /** Keeps the Core's [frame] past its callback; null when the Core gives nothing. */
        fun retain(frame: Long): VideoFrame? {
            val kept = Native.frameRetain(frame)
            if (kept == 0L) return null
            return VideoFrame(kept, Native.frameWidth(kept), Native.frameHeight(kept))
        }
    }
}
