package org.wisesip.expo

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Rect
import android.graphics.Typeface
import expo.modules.kotlin.AppContext
import expo.modules.kotlin.viewevent.EventDispatcher
import expo.modules.kotlin.views.ExpoView
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch

/** Where the views find the calls: the one [PhoneHost] of the module (set while it has `Accounts`). */
object Live {
    @Volatile var host: PhoneHost? = null
}

/**
 * The remote pictures of one call, aspect fill or fit (`scaling`, as the iOS view): each `Call.videoFrames` picture is copied into a bitmap and drawn.
 * Once a second it retries to find the call (its id may reach the view before the `Accounts` has it) and tells JavaScript how many
 * pictures it has drawn since it began showing the call (`onFrames`).
 */
class WiseSipVideoView(context: Context, appContext: AppContext) : ExpoView(context, appContext) {
    private val onFrames by EventDispatcher<Map<String, Any>>()
    private val drawn = AtomicInteger(0)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private var callId: String? = null
    private var job: Job? = null
    private var lastReported = -1
    private var ticking = false
    @Volatile private var shown: Bitmap? = null
    private val paint = Paint(Paint.FILTER_BITMAP_FLAG)
    private val source = Rect()
    private val target = Rect()
    /** Fit the whole picture in the view (bars) rather than fill it (cropped). */
    private var fit = false

    init {
        setWillNotDraw(false)
        setBackgroundColor(Color.BLACK)
    }

    fun setScaling(scaling: String) {
        fit = scaling == "fit"
        invalidate()
    }

    fun setCall(id: String) {
        if (id == callId) return
        callId = id
        job?.cancel()
        job = null
        drawn.set(0)
        lastReported = -1
        shown = null
        attach()
    }

    private fun attach() {
        val id = callId ?: return
        if (job != null) return
        val call = Live.host?.liveCall(id) ?: return
        job = scope.launch {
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
                    shown = bitmap
                    next = 1 - next
                    drawn.incrementAndGet()
                    postInvalidate()
                }
            }
        }
    }

    private val tick = object : Runnable {
        override fun run() {
            if (!ticking) return
            attach()
            val n = drawn.get()
            if (n != lastReported && n > 0) {
                lastReported = n
                onFrames(mapOf("count" to n))
            }
            postDelayed(this, 1000)
        }
    }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        ticking = true
        post(tick)
    }

    override fun onDetachedFromWindow() {
        ticking = false
        removeCallbacks(tick)
        job?.cancel()
        job = null
        super.onDetachedFromWindow()
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val bitmap = shown ?: return
        if (fit) {
            val part = aspectFitTarget(bitmap.width, bitmap.height, width, height)
            source.set(0, 0, bitmap.width, bitmap.height)
            target.set(part.left, part.top, part.right, part.bottom)
        } else {
            val part = aspectFillSource(bitmap.width, bitmap.height, width, height)
            source.set(part.left, part.top, part.right, part.bottom)
            target.set(0, 0, width, height)
        }
        canvas.drawBitmap(bitmap, source, target, paint)
    }
}

/**
 * The local picture tile. The SDK keeps its camera preview internal to its own Compose view (`LocalPreviewView`), so this module
 * draws what the iOS view draws with synthetic media (no camera runs): a test-pattern tile, as the macOS demo's self view.
 */
class WiseSipPreviewView(context: Context, appContext: AppContext) : ExpoView(context, appContext) {
    private val fill = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Color.argb(153, 255, 255, 255) }
    private val text = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.argb(204, 255, 255, 255)
        textAlign = Paint.Align.CENTER
        typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
    }

    init {
        setWillNotDraw(false)
        setBackgroundColor(Color.rgb(26, 26, 26))
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val side = minOf(width, height) * 0.4f
        val density = resources.displayMetrics.density
        text.textSize = 10f * density
        val left = (width - side) / 2
        val top = (height - side) / 2 - 6f * density
        val cell = side / 3
        // A 3 by 3 grid of squares (the iOS tile's grid symbol).
        for (row in 0 until 3) for (column in 0 until 3) {
            val gap = cell * 0.12f
            canvas.drawRect(left + column * cell + gap, top + row * cell + gap, left + (column + 1) * cell - gap, top + (row + 1) * cell - gap, fill)
        }
        canvas.drawText("Test pattern", width / 2f, top + side + 14f * density, text)
    }
}
