#if os(iOS)
import Foundation
import Network
import Testing

@testable import WiseSip
@testable import WiseSipCallKit
@testable import WiseSipPush

/// An HTTP server on a loopback port that plays the gateway: it records each request and answers what `answer` says.
final class TestGateway: @unchecked Sendable {
    struct Request: Sendable {
        var method: String
        var path: String
        var headers: [String: String]
        var body: Data
        var json: [String: Any]? { (try? JSONSerialization.jsonObject(with: body)) as? [String: Any] }
    }

    private let listener: NWListener
    private let queue = DispatchQueue(label: "test-gateway")
    private let lock = NSLock()
    private var seen: [Request] = []
    private var reply: @Sendable (Request) -> (Int, String)
    /// The `Location` of a 3xx answer.
    var location: URL?

    var requests: [Request] { lock.withLock { seen } }
    var url: URL { URL(string: "http://127.0.0.1:\(listener.port!.rawValue)")! }

    init(reply: @escaping @Sendable (Request) -> (Int, String)) async throws {
        self.reply = reply
        listener = try NWListener(using: .tcp, on: .any)
        listener.newConnectionHandler = { [unowned self] in serve($0) }
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            nonisolated(unsafe) var resumed = false
            listener.stateUpdateHandler = { state in
                switch state {
                case .ready where !resumed:
                    resumed = true
                    continuation.resume()
                case .failed(let error) where !resumed:
                    resumed = true
                    continuation.resume(throwing: error)
                default: break
                }
            }
            listener.start(queue: queue)
        }
    }

    deinit { listener.cancel() }

    private func serve(_ connection: NWConnection) {
        connection.start(queue: queue)
        read(connection, Data())
    }

    private func read(_ connection: NWConnection, _ buffer: Data) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 65536) { [self] data, _, done, error in
            var buffer = buffer
            if let data { buffer.append(data) }
            if let request = parse(buffer) {
                lock.withLock { seen.append(request) }
                // Off the listener's queue: a test may hold one answer back while the others go on.
                DispatchQueue.global().async { [self] in
                    let (status, body) = reply(request)
                    let place = location.map { "Location: \($0.absoluteString)\r\n" } ?? ""
                    let head = "HTTP/1.1 \(status) X\r\n\(place)Content-Type: application/json\r\nContent-Length: \(body.utf8.count)\r\nConnection: close\r\n\r\n"
                    connection.send(content: Data((head + body).utf8), completion: .contentProcessed { _ in connection.cancel() })
                }
            } else if error != nil || done {
                connection.cancel()
            } else {
                read(connection, buffer)
            }
        }
    }

    /// The request once the whole of it is in `data`.
    private func parse(_ data: Data) -> Request? {
        let marker = Data("\r\n\r\n".utf8)
        guard let end = data.range(of: marker) else { return nil }
        let head = String(decoding: data[..<end.lowerBound], as: UTF8.self).components(separatedBy: "\r\n")
        let first = head[0].split(separator: " ")
        guard first.count >= 2 else { return nil }
        var headers: [String: String] = [:]
        for line in head.dropFirst() {
            guard let colon = line.firstIndex(of: ":") else { continue }
            headers[line[..<colon].lowercased()] = line[line.index(after: colon)...].trimmingCharacters(in: .whitespaces)
        }
        let length = Int(headers["content-length"] ?? "") ?? 0
        let body = data[end.upperBound...]
        guard body.count >= length else { return nil }
        return Request(method: String(first[0]), path: String(first[1]), headers: headers, body: Data(body.prefix(length)))
    }
}

@MainActor private final class FakeRegistry: PushRegistering {
    var token: String? = "tok1"
    var onToken: (@MainActor (String) -> Void)?
    var onPush: (@MainActor (WakePush?) async -> Void)?
    private(set) var started = false
    func start() { started = true }
    func emit(token: String) {
        self.token = token
        onToken?(token)
    }
}

@MainActor private final class FakeStore: AccountStoring {
    var value: StoredSignIn?
    private(set) var saves = 0
    var loadError = false
    func load() throws -> StoredSignIn? {
        if loadError { throw KeychainError(status: -25308) }
        return value
    }
    func save(_ signIn: StoredSignIn) throws {
        saves += 1
        value = signIn
    }
    func clear() throws { value = nil }
}

private let created = #"{"device_id":"dev1","secret":"sec1","sip_proxy":"10.0.0.5:5090","realm":"asterisk"}"#

@MainActor private struct Rig {
    let server: TestGateway
    let registry = FakeRegistry()
    let store = FakeStore()
    let calls = PushCalls()
    let phone: Phone
    let made = Log()

    init(reply: @escaping @Sendable (TestGateway.Request) -> (Int, String)) async throws {
        server = try await TestGateway(reply: reply)
        let phone = makePhone(FakeCore())
        self.phone = phone
        let made = made
        calls.platform = .apns
        calls.topic = "org.example.app"
        calls.sandbox = false
        calls.isInBackground = { false }
        calls.makePhone = { account, _ in
            made.add("phone for \(account.user) via \(account.outboundProxy ?? "-")")
            return phone
        }
        calls.install(
            gateway: server.url, client: GatewayClient(baseURL: server.url), registry: registry, store: store,
            screen: SystemCallController(phone: nil, provider: FakeProvider()), lifecycle: false)
    }
}

/// Counts the requests that would leave the device, and fails each one.
private final class CountingProtocol: URLProtocol, @unchecked Sendable {
    private static let lock = NSLock()
    nonisolated(unsafe) private static var seen = 0
    static var count: Int { lock.withLock { seen } }
    static func reset() { lock.withLock { seen = 0 } }
    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func startLoading() {
        Self.lock.withLock { Self.seen += 1 }
        client?.urlProtocol(self, didFailWithError: URLError(.cannotConnectToHost))
    }
    override func stopLoading() {}
}

private final class Switch: @unchecked Sendable {
    private let lock = NSLock()
    private var on = false
    var value: Bool {
        get { lock.withLock { on } }
        set { lock.withLock { on = newValue } }
    }
}

@MainActor private final class FakePending: PendingDeleteFlagging {
    var deviceID: String?
    var since: Date?
    var failures = 0
}

/// A Keychain that cannot be read is not an empty one: the pending record is kept, nothing is sent and `signIn` waits.
@MainActor private func aKeychainReadErrorKeepsThePendingRecord() async throws {
    let rig = try await Rig { _ in (201, created) }
    let pending = FakePending()
    rig.calls.pendingDelete = pending
    let account = Phone.Account(user: "1061", password: "test1061", domain: "127.0.0.1")
    _ = try await rig.calls.signIn(account)
    let before = rig.server.requests.count
    pending.deviceID = "dev1"
    rig.store.loadError = true
    do {
        _ = try await rig.calls.signIn(account)
        Issue.record("signIn went on while the Keychain could not be read")
    } catch let error as GatewayError {
        #expect(error.status == nil)
    }
    #expect(pending.deviceID == "dev1", "the record was dropped on a read error")
    await rig.calls.signOut()
    #expect(pending.deviceID == "dev1", "signOut dropped the record on a read error")
    #expect(rig.server.requests.count == before, "a request left while the sign-in could not be read")
}

/// The answers of a gateway whose first DELETE hangs until `release()`.
private final class SlowDelete: @unchecked Sendable {
    private let lock = NSLock()
    private let gate = DispatchSemaphore(value: 0)
    private var posts = 0
    private var deletes = 0
    func release() { gate.signal() }
    func reply(_ request: TestGateway.Request) -> (Int, String) {
        if request.method == "POST" {
            let n = lock.withLock { posts += 1; return posts }
            return (201, n == 1 ? created : created.replacingOccurrences(of: "dev1", with: "dev2").replacingOccurrences(of: "sec1", with: "sec2"))
        }
        let n = lock.withLock { deletes += 1; return deletes }
        if n == 1 { _ = gate.wait(timeout: .now() + 20) }
        return (204, "")
    }
}

/// A removal that finishes after a newer sign-in began must not clear that sign-in or its secret.
@MainActor private func aSlowDeleteNeverClearsANewerSignIn() async throws {
    let slow = SlowDelete()
    let rig = try await Rig { slow.reply($0) }
    let pending = FakePending()
    rig.calls.pendingDelete = pending
    let account = Phone.Account(user: "1061", password: "test1061", domain: "127.0.0.1")
    _ = try await rig.calls.signIn(account)
    let calls = rig.calls
    let signOut = Task { await calls.signOut() }
    await settle { rig.server.requests.contains { $0.method == "DELETE" } }
    _ = try await rig.calls.signIn(account)
    #expect(rig.store.value?.deviceID == "dev2")
    slow.release()
    await signOut.value
    #expect(rig.store.value?.deviceID == "dev2" && rig.store.value?.secret == "sec2", "the newer sign-in was cleared")
    #expect(pending.deviceID == nil)
}

/// A record the gateway never confirms stops blocking after 5 failed tries or 7 days: the sign-in goes on, the record goes.
@MainActor private func anOldOrOftenFailedPendingRecordNoLongerBlocksSignIn() async throws {
    let lock = NSLock()
    nonisolated(unsafe) var posts = 0
    let rig = try await Rig { request in
        if request.method == "POST" {
            let n = lock.withLock { posts += 1; return posts }
            return (201, n == 1 ? created : created.replacingOccurrences(of: "dev1", with: "dev2").replacingOccurrences(of: "sec1", with: "sec2"))
        }
        return (500, "")
    }
    let pending = FakePending()
    rig.calls.pendingDelete = pending
    let account = Phone.Account(user: "1061", password: "test1061", domain: "127.0.0.1")
    _ = try await rig.calls.signIn(account)
    // Five tries fail (the sign-out is the first), and each keeps blocking the sign-in.
    await rig.calls.signOut()
    #expect(pending.deviceID == "dev1" && pending.failures == 1 && pending.since != nil)
    for n in 2...5 {
        do {
            _ = try await rig.calls.signIn(account)
            Issue.record("try \(n): signIn went on")
        } catch let error as GatewayError {
            #expect(error.status == nil)
        }
        #expect(pending.failures == n)
    }
    let deletes = rig.server.requests.filter { $0.method == "DELETE" }.count
    // The next one gives up without asking the gateway again, and the sign-in goes on.
    _ = try await rig.calls.signIn(account)
    #expect(pending.deviceID == nil, "the record still blocks after 5 failed tries")
    #expect(rig.store.value?.deviceID == "dev2")
    #expect(rig.server.requests.filter { $0.method == "DELETE" }.count == deletes)

    // A record older than 7 days is given up the same way.
    pending.deviceID = "dev2"
    pending.since = Date(timeIntervalSinceNow: -8 * 24 * 3600)
    pending.failures = 0
    _ = try await rig.calls.signIn(account)
    #expect(pending.deviceID == nil, "a record of 8 days still blocks")
    #expect(rig.store.value?.deviceID == "dev2")
}

@MainActor @Suite struct GatewayClientTests {
    @Test func signInEnrolsStoresAndStartsThePhoneBehindTheGateway() async throws {
        let rig = try await Rig { _ in (201, created) }
        let phone = try await rig.calls.signIn(Phone.Account(user: "1061", password: "test1061", domain: "127.0.0.1", port: 5070))
        #expect(phone === rig.phone)
        #expect(rig.calls.phone === rig.phone)

        let post = try #require(rig.server.requests.first)
        #expect(post.method == "POST" && post.path == "/v1/devices")
        let body = try #require(post.json)
        #expect(body["user"] as? String == "1061")
        #expect(body["password"] as? String == "test1061")
        #expect(body["platform"] as? String == "apns")
        #expect(body["token"] as? String == "tok1")
        #expect(body["topic"] as? String == "org.example.app")
        #expect(body["sandbox"] as? Bool == false)

        let stored = try #require(rig.store.value)
        #expect(stored.deviceID == "dev1" && stored.secret == "sec1" && stored.token == "tok1")
        #expect(stored.account.outboundProxy == "10.0.0.5:5090")
        #expect(rig.made.lines == ["phone for 1061 via 10.0.0.5:5090"])
    }

    @Test func aNewTokenIsOnePutAndSignOutIsOneDeleteAndAnEmptyStore() async throws {
        let refusing = Switch()
        let rig = try await Rig { request in
            if request.method == "POST" { return (201, created) }
            return request.method == "DELETE" && refusing.value ? (500, "") : (204, "")
        }
        _ = try await rig.calls.signIn(Phone.Account(user: "1061", password: "test1061", domain: "127.0.0.1"))

        rig.registry.emit(token: "tok2")
        await settle { rig.server.requests.count == 2 && rig.store.value?.token == "tok2" }
        let put = try #require(rig.server.requests.dropFirst().first)
        #expect(put.method == "PUT" && put.path == "/v1/devices/dev1/token")
        #expect(put.json?["secret"] as? String == "sec1" && put.json?["token"] as? String == "tok2")
        // The same token again is not sent again.
        rig.registry.emit(token: "tok2")
        try? await Task.sleep(for: .milliseconds(100))
        #expect(rig.server.requests.count == 2)

        await rig.calls.signOut()
        #expect(rig.server.requests.count == 3)
        let delete = rig.server.requests[2]
        #expect(delete.method == "DELETE" && delete.path == "/v1/devices/dev1")
        #expect(delete.headers["authorization"] == "Bearer sec1")
        #expect(rig.store.value == nil)
        #expect(rig.calls.phone == nil)

        // A sign-out the gateway does not confirm keeps the secret and a pending-delete record; the next launch retries it
        // until the gateway answers, and only then forgets the sign-in.
        let pending = FakePending()
        rig.calls.pendingDelete = pending
        _ = try await rig.calls.signIn(Phone.Account(user: "1061", password: "test1061", domain: "127.0.0.1"))
        let before = rig.server.requests.count
        refusing.value = true
        await rig.calls.signOut()
        #expect(rig.server.requests.count == before + 1)
        #expect(rig.store.value?.secret == "sec1" && pending.deviceID == "dev1")
        #expect(rig.calls.phone == nil)
        refusing.value = false
        let relaunched = PushCalls()
        relaunched.pendingDelete = pending
        relaunched.isInBackground = { false }
        relaunched.makePhone = { _, _ in Issue.record("the phone of a signed-out account started"); return rig.phone }
        relaunched.install(
            gateway: rig.server.url, client: GatewayClient(baseURL: rig.server.url), registry: FakeRegistry(), store: rig.store,
            screen: SystemCallController(phone: nil, provider: FakeProvider()), lifecycle: false)
        await settle { rig.store.value == nil && pending.deviceID == nil }
        let retry = try #require(rig.server.requests.last)
        #expect(retry.method == "DELETE" && retry.headers["authorization"] == "Bearer sec1")
        #expect(rig.server.requests.count == before + 2)
        #expect(relaunched.phone == nil)

        try await aKeychainReadErrorKeepsThePendingRecord()
        try await aSlowDeleteNeverClearsANewerSignIn()
        try await anOldOrOftenFailedPendingRecordNoLongerBlocksSignIn()
    }

    @Test func aRefusedSignInThrowsAndStoresNothing() async throws {
        let rig = try await Rig { _ in (401, #"{"error":"the PBX refused the credentials"}"#) }
        do {
            _ = try await rig.calls.signIn(Phone.Account(user: "1061", password: "wrong", domain: "127.0.0.1"))
            Issue.record("signIn did not throw")
        } catch let error as GatewayError {
            #expect(error.status == 401)
        }
        #expect(rig.store.value == nil && rig.store.saves == 0)
        #expect(rig.calls.phone == nil)
        #expect(rig.made.lines.isEmpty)

        // A gateway address that is not HTTPS (and not the local test gateway of a debug build) is refused before any
        // request leaves: the password would cross the network in the clear.
        let configuration = URLSessionConfiguration.ephemeral
        configuration.protocolClasses = [CountingProtocol.self]
        let session = URLSession(configuration: configuration)
        CountingProtocol.reset()
        for address in [
            "http://203.0.113.5", "http://gateway.example.com", "http://127.0.0.1.example.com", "http://localhost.example.com:8080",
            "ftp://gateway.example.com", "https://user:pw@gateway.example.com",
        ] {
            let client = GatewayClient(baseURL: URL(string: address)!, session: session)
            do {
                _ = try await client.enrol(
                    account: "1061", password: "p", platform: .apns, token: "t", topic: "org.example.app", sandbox: false)
                Issue.record("\(address) was accepted")
            } catch let error as GatewayError {
                #expect(error.status == nil, "\(address): \(error)")
            }
        }
        #expect(CountingProtocol.count == 0)
        // HTTPS, and http to this machine in a debug build (a local test gateway), go out.
        for address in ["https://gateway.example.com", "http://127.0.0.1:9", "http://localhost:9"] {
            let client = GatewayClient(baseURL: URL(string: address)!, session: session)
            _ = try? await client.enrol(
                account: "1061", password: "p", platform: .apns, token: "t", topic: "org.example.app", sandbox: false)
        }
        #expect(CountingProtocol.count == 3)
    }

    @Test func aRedirectFromTheGatewayFailsTheCallAndTheSignInBodyGoesNoFurther() async throws {
        let elsewhere = try await TestGateway { _ in (201, #"{"device_id":"d","secret":"s","sip_proxy":"127.0.0.1:5060","realm":"r"}"#) }
        let gateway = try await TestGateway { _ in (307, "{}") }
        gateway.location = elsewhere.url.appendingPathComponent("v1/devices")
        let client = GatewayClient(baseURL: gateway.url)
        do {
            _ = try await client.enrol(
                account: "1061", password: "secret-password", platform: .apns, token: "t", topic: "org.example.app", sandbox: false)
            Issue.record("enrol did not throw")
        } catch let error as GatewayError {
            #expect(error.status == nil || error.status == 307, "\(error)")
        }
        #expect(gateway.requests.count == 1)
        #expect(elsewhere.requests.isEmpty)
    }

    @Test func aStoredSignInStartsThePhoneAtInstall() async throws {
        let registry = FakeRegistry()
        let store = FakeStore()
        store.value = StoredSignIn(
            account: Phone.Account(user: "1061", password: "p", domain: "127.0.0.1", outboundProxy: "10.0.0.5:5090"),
            gateway: URL(string: "http://127.0.0.1:1")!, deviceID: "d", secret: "s", token: "tok1")
        let calls = PushCalls()
        let phone = makePhone(FakeCore())
        calls.isInBackground = { false }
        calls.makePhone = { _, _ in phone }
        calls.install(
            gateway: URL(string: "http://127.0.0.1:1")!, client: GatewayClient(baseURL: URL(string: "http://127.0.0.1:1")!),
            registry: registry, store: store, screen: SystemCallController(phone: nil, provider: FakeProvider()), lifecycle: false)
        #expect(calls.phone === phone)
        #expect(registry.started)
        // Launched into the background by a push: the push starts the phone, not the install.
        let sleeping = PushCalls()
        sleeping.isInBackground = { true }
        sleeping.makePhone = { _, _ in phone }
        sleeping.install(
            gateway: URL(string: "http://127.0.0.1:1")!, client: GatewayClient(baseURL: URL(string: "http://127.0.0.1:1")!),
            registry: FakeRegistry(), store: store, screen: SystemCallController(phone: nil, provider: FakeProvider()), lifecycle: false)
        #expect(sleeping.phone == nil)
    }
}
#endif
