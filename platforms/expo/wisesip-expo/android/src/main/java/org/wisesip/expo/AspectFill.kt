package org.wisesip.expo

/** A rectangle of a picture, in its pixels. */
data class SourceRect(val left: Int, val top: Int, val right: Int, val bottom: Int)

/**
 * The part of a [srcWidth] by [srcHeight] picture that fills a [dstWidth] by [dstHeight] view with no distortion and no bars (aspect fill):
 * the middle of the picture, cropped at the sides or at the top and bottom. Empty when either size is empty.
 */
fun aspectFillSource(srcWidth: Int, srcHeight: Int, dstWidth: Int, dstHeight: Int): SourceRect {
    if (srcWidth <= 0 || srcHeight <= 0 || dstWidth <= 0 || dstHeight <= 0) return SourceRect(0, 0, 0, 0)
    // Compare the shapes by cross-multiplying: src.w/src.h against dst.w/dst.h.
    val srcWide = srcWidth.toLong() * dstHeight
    val dstWide = dstWidth.toLong() * srcHeight
    return if (srcWide > dstWide) {
        val width = (dstWide / dstHeight).toInt()
        val left = (srcWidth - width) / 2
        SourceRect(left, 0, left + width, srcHeight)
    } else {
        val height = (srcWide / dstWidth).toInt()
        val top = (srcHeight - height) / 2
        SourceRect(0, top, srcWidth, top + height)
    }
}

/**
 * Where a [srcWidth] by [srcHeight] picture is drawn to show all of it in a [dstWidth] by [dstHeight] view with no distortion
 * (aspect fit, Swift's `.resizeAspect`): centred, with bars at the sides or above and below. Empty when either size is empty.
 */
fun aspectFitTarget(srcWidth: Int, srcHeight: Int, dstWidth: Int, dstHeight: Int): SourceRect {
    if (srcWidth <= 0 || srcHeight <= 0 || dstWidth <= 0 || dstHeight <= 0) return SourceRect(0, 0, 0, 0)
    val srcWide = srcWidth.toLong() * dstHeight
    val dstWide = dstWidth.toLong() * srcHeight
    return if (srcWide > dstWide) {
        val height = (dstWidth.toLong() * srcHeight / srcWidth).toInt()
        val top = (dstHeight - height) / 2
        SourceRect(0, top, dstWidth, top + height)
    } else {
        val width = (dstHeight.toLong() * srcWidth / srcHeight).toInt()
        val left = (dstWidth - width) / 2
        SourceRect(left, 0, left + width, dstHeight)
    }
}
