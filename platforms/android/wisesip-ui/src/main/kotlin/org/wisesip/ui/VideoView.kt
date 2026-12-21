package org.wisesip.ui

import android.graphics.Bitmap
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.wisesip.Call

/** The remote picture of [call], aspect-fit on black: each [Call.videoFrames] picture is copied into a bitmap and drawn. */
@Composable
fun VideoView(call: Call, modifier: Modifier = Modifier) {
    var shown by remember(call) { mutableStateOf<ImageBitmap?>(null) }
    LaunchedEffect(call) {
        withContext(Dispatchers.Default) {
            // Two bitmaps in turn: the one on the screen is not the one the next picture is copied into.
            val buffers = arrayOfNulls<Bitmap>(2)
            var next = 0
            call.videoFrames.collect { frame ->
                // The call closes the frame when the next arrives: it is copied here, while it is handled.
                var bitmap = buffers[next]
                if (bitmap == null || bitmap.width != frame.width || bitmap.height != frame.height) {
                    bitmap = Bitmap.createBitmap(frame.width, frame.height, Bitmap.Config.ARGB_8888)
                    buffers[next] = bitmap
                }
                if (frame.copyInto(bitmap)) {
                    shown = bitmap.asImageBitmap()
                    next = 1 - next
                }
            }
        }
    }
    Canvas(modifier.fillMaxSize().background(Color.Black)) {
        val image = shown ?: return@Canvas
        val scale = minOf(size.width / image.width, size.height / image.height)
        val width = (image.width * scale).toInt()
        val height = (image.height * scale).toInt()
        drawImage(
            image,
            dstOffset = IntOffset(((size.width - width) / 2).toInt(), ((size.height - height) / 2).toInt()),
            dstSize = IntSize(width, height),
        )
    }
}
