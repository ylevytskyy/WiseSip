package org.wisesip.telecom

import android.content.Context
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.wisesip.Phone

class TelecomConfigTest {
    @Test
    fun theConfigHasDefaultsAndEnableTelecomTakesAContextAlone() {
        val config = TelecomConfig()
        assertEquals("Unknown caller", config.displayName)
        assertTrue(config.supportsVideo)
        // spec.md: phone.enableTelecom(ctx) compiles (a reference to the call, never run).
        val call: (Phone, Context) -> AutoCloseable = { phone, context -> phone.enableTelecom(context) }
        assertNotNull(call)
    }
}
