package org.wisesip.internal

import java.net.InetAddress
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertSame
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.wisesip.Account
import org.wisesip.Accounts
import org.wisesip.MediaOptions
import org.wisesip.Phone
import org.wisesip.PhoneError
import org.wisesip.PhoneException

/** A device that changes its network: how often the Core hears of it, and the registration that a phone sends from there. */
class NetworkFollowerTest {
    /** A device whose network a test changes by hand, also after the close, as a report that was on its way comes. */
    private class TestNetworks : NetworkSource {
        @Volatile
        var report: ((DeviceNetwork?) -> Unit)? = null
        val closes = AtomicInteger()

        override fun watch(report: (DeviceNetwork?) -> Unit): AutoCloseable {
            this.report = report
            return AutoCloseable { closes.incrementAndGet() }
        }

        fun now(network: DeviceNetwork?) = report!!(network)
    }

    private fun network(id: Long, vararg addresses: String) =
        DeviceNetwork(id, addresses.map(InetAddress::getByName).toSet())

    private val home = network(100, "192.168.0.7", "2001:db8::7")
    private val mobile = network(101, "10.20.30.40")

    /** How many signals each of [reports] gives. */
    private fun signals(vararg reports: DeviceNetwork?): List<Int> {
        val networks = TestNetworks()
        val heard = AtomicInteger()
        return NetworkFollower(networks) { heard.incrementAndGet() }.use {
            reports.map { report ->
                heard.set(0)
                networks.now(report)
                heard.get()
            }
        }
    }

    // One signal for each change

    @Test
    fun twoReportsOfTheSameNetworkGiveOneSignalAndANewNetworkGivesAnother() {
        assertEquals(listOf(0, 1, 0, 1), signals(home, mobile, mobile, home))
    }

    @Test
    fun aNetworkAfterNoneGivesASignalAlsoWhenItIsTheSame() {
        assertEquals(listOf(0, 0, 0, 1), signals(home, null, null, home))
        assertEquals(listOf(0, 1, 0), signals(null, home, home))
    }

    @Test
    fun allOtherAddressesInTheSameNetworkGiveASignal() {
        assertEquals(listOf(0, 1), signals(home, network(100, "172.16.4.9")))
    }

    @Test
    fun aNewAddressBesideAKeptOneGivesNone() {
        assertEquals(
            listOf(0, 0, 0), signals(home, network(100, "192.168.0.7", "2001:db8::8"), network(100, "2001:db8::8")),
        )
    }

    @Test
    fun aNetworkWithoutAnAddressYetIsNoChange() {
        assertEquals(listOf(0, 0, 1), signals(home, network(101), mobile))
    }

    @Test
    fun nothingIsHeardAfterTheClose() {
        val networks = TestNetworks()
        val heard = AtomicInteger()
        val follower = NetworkFollower(networks) { heard.incrementAndGet() }
        networks.now(home)
        follower.close()
        follower.close()
        networks.now(mobile)
        assertEquals(1, networks.closes.get())
        assertEquals(0, heard.get())
    }

    // The phone

    private fun account(port: Int, follows: Boolean) =
        Account("7", "pw", "127.0.0.1", port, followsNetworkChanges = follows)

    private fun start(account: Account, networks: NetworkSource?) =
        NativeCoreBridge.start(account, 48_000, networks = networks)

    @Test
    fun aPhoneThatFollowsTheDeviceRegistersFromItsNewNetwork() {
        SipServer().use { sip ->
            val networks = TestNetworks()
            val core = start(account(sip.port, true), networks)
            try {
                networks.now(home)
                await("a registration") { sip.contacts.isNotEmpty() }
                val before = sip.contacts.last()
                networks.now(mobile)
                await("a registration from another port", { sip.contacts }) { sip.contacts.last() != before }
            } finally {
                runBlocking { core.stop() }
            }
            assertEquals(1, networks.closes.get())
        }
    }

    @Test
    fun aPhoneThatDoesNotFollowWatchesNothing() {
        SipServer().use { sip ->
            val networks = TestNetworks()
            val core = start(account(sip.port, false), networks)
            runBlocking { core.stop() }
            assertEquals(null, networks.report)
        }
    }

    @Test
    fun aPhoneThatCannotWatchDoesNotStart() {
        SipServer().use { sip ->
            val refused = assertThrows(PhoneException::class.java) { start(account(sip.port, true), null) }
            assertEquals(PhoneError.InvalidArgument, refused.error)
            assertThrows(PhoneException::class.java) { Phone(account(sip.port, true), MediaOptions.Synthetic) }
            Accounts(MediaOptions.Synthetic).use { accounts ->
                assertThrows(PhoneException::class.java) { accounts.add(account(sip.port, true)) }
            }
            assertTrue("${sip.contacts}", sip.contacts.isEmpty())
        }
    }

    @Test
    fun aPhoneWhoseWatchFailsIsStoppedAndSaysWhy() {
        SipServer().use { sip ->
            val failure = SecurityException("no permission")
            val stops = AtomicInteger()
            val thrown = assertThrows(SecurityException::class.java) {
                NativeCoreBridge.start(
                    account(sip.port, true), 48_000, networks = { throw failure },
                    nativeStop = { phone -> Native.phoneStop(phone).also { stops.incrementAndGet() } },
                )
            }
            assertSame(failure, thrown)
            await("the stop of the phone") { stops.get() == 1 }
        }
    }

    // Accounts

    @Test
    fun anAccountThatDoesNotSayStaysWhereItIs() {
        assertFalse(Account("7", "pw", "d").followsNetworkChanges)
        assertTrue("followsNetworkChanges=true" in "${account(5060, true)}")
    }
}
