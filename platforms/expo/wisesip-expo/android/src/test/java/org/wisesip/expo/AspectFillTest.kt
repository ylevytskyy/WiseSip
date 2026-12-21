package org.wisesip.expo

import org.junit.Assert.assertEquals
import org.junit.Test

class AspectFillTest {
    @Test fun a_wider_picture_is_cropped_at_the_sides() {
        // 1280x720 into a 100x100 square: the middle 720x720 fills it.
        assertEquals(SourceRect(280, 0, 1000, 720), aspectFillSource(1280, 720, 100, 100))
    }

    @Test fun a_taller_picture_is_cropped_at_top_and_bottom() {
        // 720x1280 into a 200x100 box (2:1): the middle 720x360 fills it.
        assertEquals(SourceRect(0, 460, 720, 820), aspectFillSource(720, 1280, 200, 100))
    }

    @Test fun a_picture_of_the_same_shape_is_not_cropped() {
        assertEquals(SourceRect(0, 0, 640, 480), aspectFillSource(640, 480, 320, 240))
    }

    @Test fun an_empty_view_or_picture_gives_an_empty_rectangle() {
        assertEquals(SourceRect(0, 0, 0, 0), aspectFillSource(640, 480, 0, 240))
        assertEquals(SourceRect(0, 0, 0, 0), aspectFillSource(0, 0, 320, 240))
    }

    @Test fun fit_puts_a_wider_picture_in_a_band_across_the_middle() {
        // 1280x720 into a 400x800 portrait view: 400x225, centred, bars above and below.
        assertEquals(SourceRect(0, 287, 400, 512), aspectFitTarget(1280, 720, 400, 800))
    }

    @Test fun fit_puts_a_taller_picture_in_a_column_down_the_middle() {
        // 720x1280 into a 400x400 square: 225x400, centred, bars at the sides.
        assertEquals(SourceRect(87, 0, 312, 400), aspectFitTarget(720, 1280, 400, 400))
    }

    @Test fun fit_of_the_same_shape_or_empty() {
        assertEquals(SourceRect(0, 0, 320, 240), aspectFitTarget(640, 480, 320, 240))
        assertEquals(SourceRect(0, 0, 0, 0), aspectFitTarget(0, 480, 320, 240))
    }
}
