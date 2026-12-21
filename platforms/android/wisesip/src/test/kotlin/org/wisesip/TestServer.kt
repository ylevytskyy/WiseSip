package org.wisesip

/**
 * The server the tests run against, from the variables `scripts/with-testproxy.sh` (and the
 * gate stages) export: `WISESIP_TEST_SERVER` (`host:port`), `WISESIP_TEST_SERVER_KIND`
 * (`testproxy` or `pbx`) and `WISESIP_TEST_USERS` (2 to 4 `user:password` pairs, comma-separated,
 * for phones a, b, c and d). Tests other than the conformance runner use phones a and b only.
 */
internal object TestServer {
    class User(val name: String, val password: String)

    private fun variable(name: String): String =
        System.getenv(name)?.takeIf { it.isNotBlank() }
            ?: error("$name is not set: run the tests under scripts/with-testproxy.sh")

    private val address = variable("WISESIP_TEST_SERVER")

    val host: String = address.substringBeforeLast(':')
    val port: Int = address.substringAfterLast(':').toInt()
    val kind: String = variable("WISESIP_TEST_SERVER_KIND")

    // The first two pairs, read as they are: a longer or odder list is the conformance runner's to refuse.
    private val firstTwo: List<User> =
        variable("WISESIP_TEST_USERS").split(',').take(2).map {
            User(it.substringBefore(':'), it.substringAfter(':'))
        }

    /** Phone a. */
    val a: User = firstTwo[0]

    /** Phone b. */
    val b: User = firstTwo[1]

    /** The whole server of the environment for the conformance runner; throws when the user list is not 2 to 4 pairs. */
    val endpoint: Endpoint by lazy { Endpoint(host, port, kind, parseUsers(variable("WISESIP_TEST_USERS"))) }
}

/** A server and the users of phones a to d; [users] holds 2 to 4. */
internal class Endpoint(val host: String, val port: Int, val kind: String, val users: List<TestServer.User>)

/** The `user:password` pairs of `WISESIP_TEST_USERS`; [IllegalArgumentException] for fewer than 2, more than 4, or a pair that is not one. */
internal fun parseUsers(text: String): List<TestServer.User> {
    val pairs = text.split(',')
    val users = pairs.map { pair ->
        val colon = pair.indexOf(':')
        require(colon > 0 && colon < pair.length - 1) { "WISESIP_TEST_USERS has \"$pair\", which is not user:password" }
        TestServer.User(pair.substring(0, colon), pair.substring(colon + 1))
    }
    require(users.size in 2..4) { "WISESIP_TEST_USERS holds ${users.size} pairs, wanted 2 to 4" }
    return users
}
