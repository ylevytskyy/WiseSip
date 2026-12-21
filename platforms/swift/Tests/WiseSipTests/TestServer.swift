import Foundation

/// The server the tests talk to, from the environment `scripts/with-testproxy.sh` sets
/// (`WISESIP_TEST_SERVER`, `WISESIP_TEST_SERVER_KIND`, `WISESIP_TEST_USERS`). `current` is nil when
/// one of them is missing or malformed; a test that needs a server is then disabled.
struct TestServer: Sendable {
    struct User: Sendable, Equatable {
        var name: String
        var password: String
    }

    var host: String
    var port: UInt16
    /// `testproxy` or `pbx`.
    var kind: String
    /// The first two are the phones `a` and `b` of a scenario.
    var users: [User]

    static let current: TestServer? = TestServer(environment: ProcessInfo.processInfo.environment)

    init?(environment: [String: String]) {
        guard let address = environment["WISESIP_TEST_SERVER"], !address.isEmpty,
            let kind = environment["WISESIP_TEST_SERVER_KIND"], !kind.isEmpty,
            let list = environment["WISESIP_TEST_USERS"], !list.isEmpty,
            let colon = address.lastIndex(of: ":"),
            let port = UInt16(address[colon...].dropFirst())
        else { return nil }
        let users = list.split(separator: ",").compactMap { entry -> User? in
            guard let sep = entry.firstIndex(of: ":") else { return nil }
            return User(name: String(entry[..<sep]), password: String(entry[sep...].dropFirst()))
        }
        guard users.count >= 2 else { return nil }
        self.host = String(address[..<colon])
        self.port = port
        self.kind = kind
        self.users = users
    }

    var a: User { users[0] }
    var b: User { users[1] }
}
