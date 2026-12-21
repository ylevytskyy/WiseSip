package org.wisesip.media

import org.junit.Assert.assertEquals
import org.junit.Test

/**
 * A service started with startForegroundService must call startForeground, or Android ends the app: a stop that comes
 * before the service has begun is done by the service itself, once it is in the foreground.
 */
class CallServiceWishTest {
    @Test
    fun aServiceThatBeginsWhileItIsWantedStaysAndAStopThenStopsIt() {
        val wish = CallServiceWish()
        wish.want()
        assertEquals(true, wish.begun())
        assertEquals("the stop is the caller's", true, wish.unwant())
    }

    @Test
    fun aStopBeforeTheServiceHasBegunIsLeftToTheServiceWhichEndsAsItBegins() {
        val wish = CallServiceWish()
        wish.want()
        assertEquals("nothing to stop yet", false, wish.unwant())
        assertEquals("it ends itself", false, wish.begun())
    }

    @Test
    fun aCallThatComesBackBeforeTheServiceHasBegunKeepsIt() {
        val wish = CallServiceWish()
        wish.want()
        wish.unwant()
        wish.want()
        assertEquals(true, wish.begun())
    }

    @Test
    fun aServiceThatHasEndedIsNotStoppedAgain() {
        val wish = CallServiceWish()
        wish.want()
        wish.begun()
        wish.ended()
        assertEquals(false, wish.unwant())
    }

    @Test
    fun theServiceStaysWhileAnyOfTwoAccountsWantsItAndTheLastStopsIt() {
        val wish = CallServiceWish()
        wish.want()
        wish.want()
        assertEquals(true, wish.begun())
        assertEquals("the other one still wants it", false, wish.unwant())
        assertEquals("the last one stops it", true, wish.unwant())
    }

    @Test
    fun aRefusalOfOneDoesNotEndTheServiceAnotherIsStarting() {
        val wish = CallServiceWish()
        wish.want()
        wish.want()
        assertEquals("the refused one stops nothing", false, wish.unwant())
        assertEquals(true, wish.begun())
    }

    @Test
    fun aServiceAskedToStopIsNotStoppedAgainBeforeItHasEnded() {
        val wish = CallServiceWish()
        wish.want()
        wish.begun()
        assertEquals(true, wish.unwant())
        wish.want()
        assertEquals("the new start has not begun yet", false, wish.unwant())
    }
}
