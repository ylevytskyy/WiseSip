package org.wisesip.push

import android.util.Log
import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage

/**
 * The module's Firebase service (declared in its manifest): a message of the Push Gateway wakes the call
 * ([WakeCoordinator]); any other message goes to [PushCalls.onOtherMessage]; a new token goes to the gateway.
 */
class WiseSipMessagingService : FirebaseMessagingService() {
    override fun onMessageReceived(message: RemoteMessage) {
        val push = WakePush.parse(message.data)
        if (push == null) {
            PushCalls.onOtherMessage?.invoke(message)
            return
        }
        PushCalls.applicationContext = applicationContext
        try {
            PushCalls.wake(push)
        } catch (e: IllegalStateException) {
            // The app has no gateway set: a push of this module's gateway cannot be answered.
            Log.w("WiseSipPush", "a call push arrived and the module has no gateway: ${e.message}")
        }
    }

    override fun onNewToken(token: String) {
        PushCalls.applicationContext = applicationContext
        PushCalls.newToken(token)
    }
}
