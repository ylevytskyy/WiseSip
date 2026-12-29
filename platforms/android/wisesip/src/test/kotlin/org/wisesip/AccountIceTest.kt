package org.wisesip

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.wisesip.internal.Asked
import org.wisesip.internal.CoreEvent
import org.wisesip.internal.IceArrays
import org.wisesip.internal.PathChange
import org.wisesip.internal.Server
import org.wisesip.internal.SipServer
import org.wisesip.internal.Udp
import org.wisesip.internal.answerWithIce
import org.wisesip.internal.pathChangeOf

/** The ICE setting of an [Account] and its servers, down to what a phone sends for them. */
@OptIn(ExperimentalCoroutinesApi::class)
class AccountIceTest {
    private fun account(ice: Ice, servers: List<IceServer> = emptyList(), port: Int = 5060) =
        Account("7", "pw", "127.0.0.1", port, ice = ice, iceServers = servers)

    /** One of each kind, each field with a value of its own. */
    private val everyKind = listOf(
        IceServer(IceServer.Kind.Stun, "stun.test"),
        IceServer(IceServer.Kind.TurnUdp, "192.0.2.1", 3479, "anna", "word-a"),
        IceServer(IceServer.Kind.TurnTcp, "2001:db8::1", 443, "ben", "word-b"),
        IceServer(IceServer.Kind.TurnTls, "turn.test", user = "cleo", password = "word-c"),
    )

    private fun turn(server: Server, user: String, password: String) =
        IceServer(IceServer.Kind.TurnUdp, "127.0.0.1", server.port, user, password)

    /** Runs [test] with a registered phone of [account] and stops it. */
    private fun withPhone(account: Account, test: suspend (Phone) -> Unit) = runBlocking {
        val phone = Phone(account, MediaOptions.Custom)
        try {
            withTimeout(15_000) { phone.registration.first { it is Registration.Registered } }
            test(phone)
        } finally {
            phone.stop()
        }
    }

    private suspend fun Phone.call() = withTimeout(30_000) { startCall("1003", video = false).awaitEnded() }

    // To the Core

    @Test
    fun anAccountWithServersMapsToTheArraysOfTheCore() {
        val arrays = IceArrays(account(Ice.On, everyKind).iceServers)

        assertEquals(listOf(1, 2, 3, 4), arrays.kinds.toList())
        assertEquals(listOf("stun.test", "192.0.2.1", "2001:db8::1", "turn.test"), arrays.hosts.toList())
        assertEquals(listOf(0, 3479, 443, 0), arrays.ports.toList())
        assertEquals(listOf("", "anna", "ben", "cleo"), arrays.users.toList())
        assertEquals(listOf("", "word-a", "word-b", "word-c"), arrays.passwords.toList())
    }

    @Test
    fun eachIceSettingHasItsValueOfTheCore() {
        assertEquals(listOf(Ice.Off to 0, Ice.On to 1, Ice.RelayOnly to 2), Ice.entries.map { it to it.code })
    }

    @Test
    fun anAccountThatNamesNoIceIsOffWithoutServers() {
        val account = Account("7", "pw", "d")

        assertEquals(Ice.Off, account.ice)
        assertEquals(emptyList<IceServer>(), account.iceServers)
    }

    @Test
    fun noPrintedTextHasThePasswordOfAServer() {
        val account = account(Ice.RelayOnly, listOf(IceServer(IceServer.Kind.TurnTls, "turn.test", 443, "anna", "s3cret-word")))

        for (text in listOf("${account.iceServers[0]}", "${account.iceServers}", "$account")) {
            assertTrue("the password is shown: $text", "s3cret-word" !in text)
            assertTrue("the server is not named: $text", "turn.test" in text && "anna" in text && "443" in text)
        }
        assertTrue("$account", "RelayOnly" in "$account")
    }

    // What a phone sends

    @Test
    fun aCallOffersWhatTheAccountSays() {
        Server("word", grants = true).use { server ->
            val offered = Ice.entries.associateWith { ice ->
                SipServer().use { sip ->
                    withPhone(account(ice, listOf(turn(server, "anna", "word")), sip.port)) { it.call() }
                    val offer = sip.offers.first()
                    assertEquals("$ice: $offer", ice != Ice.Off, "a=ice-ufrag:" in offer)
                    offer.split("\r\n").filter { it.startsWith("a=candidate:") }
                }
            }
            assertEquals(emptyList<String>(), offered[Ice.Off])
            assertTrue("$offered", offered.getValue(Ice.On).any { " typ host" in it })
            val relayed = offered.getValue(Ice.RelayOnly)
            assertTrue("$relayed", relayed.isNotEmpty() && relayed.all { " ${Server.RELAYED} typ relay" in it })
        }
    }

    @Test
    fun everyServerIsAskedWithItsOwnUserAndPassword() {
        SipServer().use { sip ->
            Server("").use { stun ->
                Server("word-a").use { a ->
                    Server("word-b").use { b ->
                        // The first is nobody's address, so whoever asks at the host of another asks nobody.
                        val servers = listOf(
                            IceServer(IceServer.Kind.TurnUdp, "192.0.2.1", user = "nobody", password = "word"),
                            IceServer(IceServer.Kind.Stun, "127.0.0.1", stun.port), turn(a, "anna", "word-a"), turn(b, "ben", "word-b"),
                        )
                        withPhone(account(Ice.On, servers, sip.port)) { it.call() }
                        assertEquals(setOf(Asked("binding", null)), stun.asked.toSet())
                        assertEquals(setOf("anna"), a.users)
                        assertEquals(setOf("ben"), b.users)
                    }
                }
            }
        }
    }

    // Another list

    @Test
    fun aNewListIsForTheCallsAfterIt() {
        SipServer().use { sip ->
            Server("new", grants = true).use { server ->
                val account = account(Ice.RelayOnly, listOf(turn(server, "anna", "old")), sip.port)
                var stopped: Phone? = null
                withPhone(account) { phone ->
                    phone.call()
                    assertEquals(setOf(null), server.users)
                    // Without a relay a phone that may use nothing else calls nobody.
                    assertEquals(0, sip.offers.size)

                    phone.setIceServers(listOf(turn(server, "ben", "new")))
                    server.asked.clear()
                    phone.call()
                    assertEquals(setOf("ben"), server.users)
                    assertEquals(1, sip.offers.size)
                    assertEquals(account, phone.account)

                    phone.setIceServers(emptyList())
                    server.asked.clear()
                    phone.call()
                    assertEquals(emptyList<Asked>(), server.asked.toList())
                    assertEquals(1, sip.offers.size)
                    stopped = phone
                }
                val refused = assertThrows(PhoneException::class.java) { stopped!!.setIceServers(emptyList()) }
                assertEquals(PhoneError.Stopped, refused.error)
            }
        }
    }

    @Test
    fun aListThatCannotBeIsRefusedAndChangesNothing() {
        fun turn(host: String, port: Int = 0, user: String = "u", password: String = "p") =
            listOf(IceServer(IceServer.Kind.TurnUdp, host, port, user, password))
        SipServer().use { sip ->
            Server("word").use { server ->
                val bad = listOf(
                    turn("turn:h") to PhoneError.InvalidArgument,
                    turn("") to PhoneError.InvalidArgument,
                    turn("h\u0000") to PhoneError.InvalidArgument,
                    turn("h", user = "u\u0000") to PhoneError.InvalidArgument,
                    turn("h", password = "p\u0000") to PhoneError.InvalidArgument,
                    turn("h", port = 65_536) to PhoneError.InvalidArgument,
                    turn("h", port = -1) to PhoneError.InvalidArgument,
                    turn("h", user = "") to PhoneError.InvalidArgument,
                    turn("h", password = "") to PhoneError.InvalidArgument,
                    listOf("a", "b").map { IceServer(IceServer.Kind.Stun, it) } to PhoneError.Unsupported,
                )
                withPhone(account(Ice.RelayOnly, listOf(turn(server, "anna", "word")), sip.port)) { phone ->
                    for ((servers, error) in bad) {
                        val refused = assertThrows("$servers", PhoneException::class.java) { phone.setIceServers(servers) }
                        assertEquals("$servers", error, refused.error)
                        val notStarted = assertThrows("$servers", PhoneException::class.java) {
                            Phone(account(Ice.On, servers, sip.port), MediaOptions.Custom).close()
                        }
                        assertEquals("$servers", error, notStarted.error)
                    }
                    phone.call()
                    assertEquals(setOf("anna"), server.users)
                }
            }
        }
    }

    // The way of the media

    @Test
    fun theCoresWordOnAWayIsCopiedWithItsStream() {
        for ((change, path) in listOf(10 to MediaPath.Interrupted, 11 to MediaPath.Failed, 12 to MediaPath.Normal)) {
            assertEquals(PathChange(isAudio = true, path), pathChangeOf(change, 1))
            assertEquals(PathChange(isAudio = false, path), pathChangeOf(change, 2))
            // A stream this SDK does not know.
            assertEquals(null, pathChangeOf(change, 0))
            assertEquals(null, pathChangeOf(change, 9))
        }
        for (other in (0..9) + 13) assertEquals("$other", null, pathChangeOf(other, 1))
    }

    @Test
    fun aCallShowsTheWayOfEachStream() = runTest {
        val core = FakeCore()
        val phone = Phone(MediaOptions.Custom, null, core, StandardTestDispatcher(testScheduler))
        core.send(snapshot())
        runCurrent()
        val call = phone.calls.value.single()
        val active = snapshot(state = CallState.Active, answered = true)
        fun paths() = listOf(call.audioPath.value, call.videoPath.value)
        fun after(path: PathChange?): List<MediaPath> {
            core.send(CoreEvent.CallChanged(active, path))
            runCurrent()
            return paths()
        }

        assertEquals(listOf(MediaPath.Normal, MediaPath.Normal), paths())
        assertEquals(listOf(MediaPath.Interrupted, MediaPath.Normal), after(PathChange(isAudio = true, MediaPath.Interrupted)))
        assertEquals(listOf(MediaPath.Interrupted, MediaPath.Failed), after(PathChange(isAudio = false, MediaPath.Failed)))
        assertEquals(listOf(MediaPath.Interrupted, MediaPath.Failed), after(null))
        assertEquals(listOf(MediaPath.Normal, MediaPath.Failed), after(PathChange(isAudio = true, MediaPath.Normal)))
        assertEquals(listOf(MediaPath.Normal, MediaPath.Normal), after(PathChange(isAudio = false, MediaPath.Normal)))
        assertEquals(CallState.Active, call.state.value)
        phone.stop()
    }

    /** It takes the 15 s that the Core gives a call to find its way. */
    @Test
    fun aWayThatIsNotFoundIsShown() {
        Udp { emptyList() }.use { silent ->
            SipServer(answerWithIce(silent.port)).use { sip ->
                withPhone(account(Ice.On, port = sip.port)) { phone ->
                    val call = phone.startCall("1003", video = false)
                    withTimeout(10_000) { call.state.first { it == CallState.Active } }
                    assertEquals(MediaPath.Normal, call.audioPath.value)
                    withTimeout(30_000) { call.audioPath.first { it != MediaPath.Normal } }
                    assertEquals(listOf(MediaPath.Failed, MediaPath.Normal), listOf(call.audioPath.value, call.videoPath.value))
                    assertEquals(CallState.Active, call.state.value)
                }
            }
        }
    }
}
