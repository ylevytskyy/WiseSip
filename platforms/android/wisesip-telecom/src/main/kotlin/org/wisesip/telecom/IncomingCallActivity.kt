package org.wisesip.telecom

import android.os.Build
import android.os.Bundle
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.compose.ui.platform.ComposeView
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import org.wisesip.CallState
import org.wisesip.ui.IncomingCallScreen

/**
 * The screen of a call that rings here: it shows over the lock screen and turns the screen on, hosts
 * [IncomingCallScreen], and finishes when the call stops ringing; after an answer it opens the app's call screen
 * ([IncomingCallUiConfig.contentActivity]) when there is one. The system starts it through the full-screen intent of the
 * call notification.
 */
class IncomingCallActivity : ComponentActivity() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (Build.VERSION.SDK_INT >= 27) {
            setShowWhenLocked(true)
            setTurnScreenOn(true)
        } else {
            @Suppress("DEPRECATION")
            window.addFlags(WindowManager.LayoutParams.FLAG_SHOW_WHEN_LOCKED or WindowManager.LayoutParams.FLAG_TURN_SCREEN_ON)
        }
        val ui = IncomingCallUiRegistry.current
        val call = ui?.phone?.calls?.value?.firstOrNull { it.id == callIdOf(intent) }
        if (call == null || call.state.value != CallState.Incoming) {
            finish()
            return
        }
        setContentView(ComposeView(this).apply { setContent { IncomingCallScreen(call) } })
        scope.launch {
            val state = call.state.first { it != CallState.Incoming }
            val next = ui.config.contentActivity
            if (state == CallState.Active && next != null) startActivity(android.content.Intent(this@IncomingCallActivity, next))
            finish()
        }
    }

    override fun onDestroy() {
        scope.cancel()
        super.onDestroy()
    }
}
