package org.wisesip.internal

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import java.net.InetAddress

/** The network that the device uses now: what the system calls it, and the addresses the device has there. */
internal data class DeviceNetwork(val id: Long, val addresses: Set<InetAddress>) {
    /** One network can change some of its addresses; when it has none of them left, no connection is either. */
    fun isSameAs(other: DeviceNetwork): Boolean = id == other.id && addresses.any { it in other.addresses }
}

/**
 * What reports the network of the device, now and at every change (null: none), one report at a time, until what it
 * returned is closed.
 */
internal fun interface NetworkSource {
    fun watch(report: (DeviceNetwork?) -> Unit): AutoCloseable
}

/**
 * Turns the reports of a [NetworkSource] into one signal for each change of the device's network. The first network is the
 * one the phone started on, so it gives none. [changed] is called on the thread of the source; it must not wait.
 */
internal class NetworkFollower(source: NetworkSource, private val changed: () -> Unit) : AutoCloseable {
    private val lock = Any()
    private var last: DeviceNetwork? = null
    private var wasLost = false
    private var closed = false

    private val watch = source.watch { if (isChange(it)) changed() }

    private fun isChange(report: DeviceNetwork?): Boolean = synchronized(lock) {
        when {
            closed -> false
            report == null -> {
                wasLost = true
                false
            }
            // Not usable yet: its addresses come with another report.
            report.addresses.isEmpty() -> false
            else -> {
                val isChange = wasLost || last?.isSameAs(report) == false
                last = report
                wasLost = false
                isChange
            }
        }
    }

    /** No signal begins after it. It waits for no signal. */
    override fun close() {
        synchronized(lock) {
            if (closed) return
            closed = true
        }
        watch.close()
    }
}

/** The network of this device, as the system chooses it for new connections. */
internal class SystemNetworks(private val context: Context) : NetworkSource {
    override fun watch(report: (DeviceNetwork?) -> Unit): AutoCloseable {
        val manager = context.getSystemService(ConnectivityManager::class.java)
        val callback = object : ConnectivityManager.NetworkCallback() {
            // It comes after every onAvailable, which has no addresses.
            override fun onLinkPropertiesChanged(network: Network, properties: LinkProperties) {
                // A link-local address can stay the same in another network.
                val addresses = properties.linkAddresses.map { it.address }.filterNot { it.isLinkLocalAddress }
                report(DeviceNetwork(network.networkHandle, addresses.toSet()))
            }

            override fun onLost(network: Network) = report(null)
        }
        // The callback says nothing until there is a network.
        if (manager.activeNetwork == null) report(null)
        manager.registerDefaultNetworkCallback(callback)
        return AutoCloseable { manager.unregisterNetworkCallback(callback) }
    }
}
