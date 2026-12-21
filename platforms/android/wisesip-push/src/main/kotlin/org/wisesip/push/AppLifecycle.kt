package org.wisesip.push

import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner

/**
 * Tells [onChange] whether the app's process is in the foreground (some activity is started), now and at every change:
 * with it the phone registers at the gateway in the foreground and goes away in the background, so that the gateway pushes.
 * [owner] is [ProcessLifecycleOwner] in the app; a test passes its own.
 */
internal class AppLifecycle(
    private val owner: LifecycleOwner = ProcessLifecycleOwner.get(),
    private val onChange: (foreground: Boolean) -> Unit,
) : DefaultLifecycleObserver {
    /** Must run on the main thread (the lifecycle's rule). */
    fun start() {
        // Adding the observer replays the events up to the current state: a process that is started gets onStart at once.
        owner.lifecycle.addObserver(this)
    }

    override fun onStart(owner: LifecycleOwner) = onChange(true)

    override fun onStop(owner: LifecycleOwner) = onChange(false)
}
