#if os(iOS)
import Foundation

/// What the gateway answers to an enrolment.
struct Enrolment: Equatable, Sendable {
    var deviceID: String
    var secret: String
    /// `host:port` of the gateway's SIP socket: the app's outbound proxy.
    var sipProxy: String
    var realm: String
}

/// The push service the device is enrolled for.
enum PushPlatform: String, Sendable { case apns, fcm, webhook }

/// The gateway refused, or did not answer as it should. `status` is the HTTP status, nil when there was none.
public struct GatewayError: Error, Equatable, Sendable, CustomStringConvertible {
    public var status: Int?
    public var reason: String
    public var description: String { status.map { "the gateway answered \($0): \(reason)" } ?? "the gateway: \(reason)" }
}

/// What `PushCalls` asks of the gateway (a test gives it a fake).
protocol GatewayClienting: Sendable {
    func enrol(
        account: String, password: String, platform: PushPlatform, token: String, topic: String?, sandbox: Bool
    ) async throws -> Enrolment
    func updateToken(deviceID: String, secret: String, token: String) async throws
    func delete(deviceID: String, secret: String) async throws
}

/// The gateway's HTTP API (docker/gateway/README.md; the paths of the Push Gateway's enrolment), on `URLSession`.
struct GatewayClient: GatewayClienting {
    let baseURL: URL
    let session: URLSession

    /// A session that refuses every redirect: the sign-in body (the SIP password) goes only to `baseURL`. The redirect
    /// answer then reaches `send` as the response, whose status is not the expected one.
    static let session = URLSession(configuration: .default, delegate: RefusesRedirects(), delegateQueue: nil)

    private final class RefusesRedirects: NSObject, URLSessionTaskDelegate, Sendable {
        func urlSession(
            _ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
            newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void
        ) { completionHandler(nil) }
    }

    init(baseURL: URL, session: URLSession = GatewayClient.session) {
        self.baseURL = baseURL
        self.session = session
    }

    private struct Created: Decodable {
        var device_id: String
        var secret: String
        var sip_proxy: String
        var realm: String
    }

    func enrol(
        account: String, password: String, platform: PushPlatform, token: String, topic: String?, sandbox: Bool
    ) async throws -> Enrolment {
        var body: [String: Any] = [
            "user": account, "password": password, "platform": platform.rawValue, "token": token, "sandbox": sandbox,
        ]
        if let topic { body["topic"] = topic }
        let data = try await send("POST", "v1/devices", json: body, expecting: 201)
        guard let created = try? JSONDecoder().decode(Created.self, from: data) else {
            throw GatewayError(status: 201, reason: "the answer is not {device_id, secret, sip_proxy, realm}")
        }
        return Enrolment(deviceID: created.device_id, secret: created.secret, sipProxy: created.sip_proxy, realm: created.realm)
    }

    func updateToken(deviceID: String, secret: String, token: String) async throws {
        _ = try await send("PUT", "v1/devices/\(deviceID)/token", json: ["secret": secret, "token": token], expecting: 204)
    }

    func delete(deviceID: String, secret: String) async throws {
        _ = try await send("DELETE", "v1/devices/\(deviceID)", json: nil, bearer: secret, expecting: 204)
    }

    /// HTTPS only; plain http only to this machine (`localhost`, `127.0.0.1`: a local test gateway) in a debug
    /// build. The sign-in carries the SIP password and the gateway names the phone's SIP server, so nothing else may carry it.
    static func isPermitted(_ url: URL) -> Bool {
        guard let scheme = url.scheme?.lowercased(), let host = url.host?.lowercased(), url.user == nil, url.password == nil
        else { return false }
        if scheme == "https" { return true }
        #if DEBUG
        return scheme == "http" && (host == "localhost" || host == "127.0.0.1")
        #else
        return false
        #endif
    }

    private func send(
        _ method: String, _ path: String, json: [String: Any]?, bearer: String? = nil, expecting: Int
    ) async throws -> Data {
        guard Self.isPermitted(baseURL) else {
            throw GatewayError(
                status: nil, reason: "the gateway address must be https (http only to localhost in a debug build)")
        }
        var request = URLRequest(url: baseURL.appendingPathComponent(path), timeoutInterval: 15)
        request.httpMethod = method
        if let json {
            request.httpBody = try JSONSerialization.data(withJSONObject: json)
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        }
        if let bearer { request.setValue("Bearer \(bearer)", forHTTPHeaderField: "Authorization") }
        let (data, response): (Data, URLResponse)
        do { (data, response) = try await session.data(for: request) } catch {
            throw GatewayError(status: nil, reason: error.localizedDescription)
        }
        guard let http = response as? HTTPURLResponse else { throw GatewayError(status: nil, reason: "no HTTP answer") }
        guard http.statusCode == expecting else {
            let said = (try? JSONSerialization.jsonObject(with: data) as? [String: Any])?["error"] as? String
            throw GatewayError(status: http.statusCode, reason: said ?? "unexpected status")
        }
        return data
    }
}
#endif
