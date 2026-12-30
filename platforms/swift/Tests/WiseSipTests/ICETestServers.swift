import CryptoKit
import Darwin
import Foundation

/// A UDP socket on the loopback interface; what `answer` makes of a packet goes back to its sender.
class UDPServer: @unchecked Sendable {
    let port: UInt16
    private let source: any DispatchSourceRead

    init(answer: @escaping @Sendable ([UInt8]) -> [UInt8]?) throws {
        let descriptor = socket(AF_INET, SOCK_DGRAM, 0)
        var address = sockaddr_in()
        address.sin_family = sa_family_t(AF_INET)
        address.sin_addr.s_addr = INADDR_LOOPBACK.bigEndian
        var length = socklen_t(MemoryLayout<sockaddr_in>.size)
        let bound = withUnsafeMutablePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.bind(descriptor, $0, length) == 0 && getsockname(descriptor, $0, &length) == 0
            }
        }
        guard descriptor >= 0, bound else { throw POSIXError(.init(rawValue: errno) ?? .EIO) }
        port = UInt16(bigEndian: address.sin_port)
        source = DispatchSource.makeReadSource(fileDescriptor: descriptor, queue: DispatchQueue(label: "udp-server"))
        source.setEventHandler {
            var packet = [UInt8](repeating: 0, count: 4096)
            var from = sockaddr_storage()
            var fromLength = socklen_t(MemoryLayout<sockaddr_storage>.size)
            withUnsafeMutablePointer(to: &from) {
                $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { from in
                    let count = recvfrom(descriptor, &packet, packet.count, 0, from, &fromLength)
                    guard count > 0, let reply = answer(Array(packet[..<count])) else { return }
                    _ = sendto(descriptor, reply, reply.count, 0, from, fromLength)
                }
            }
        }
        source.setCancelHandler { close(descriptor) }
        source.resume()
    }

    deinit { source.cancel() }
}

/// A TCP SIP server on the loopback interface that accepts one registration and then closes the connection.
final class TCPServerThatHangsUp: Sendable {
    let port: UInt16

    init() throws {
        let descriptor = socket(AF_INET, SOCK_STREAM, 0)
        var address = sockaddr_in()
        address.sin_family = sa_family_t(AF_INET)
        address.sin_addr.s_addr = INADDR_LOOPBACK.bigEndian
        var length = socklen_t(MemoryLayout<sockaddr_in>.size)
        let bound = withUnsafeMutablePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.bind(descriptor, $0, length) == 0 && getsockname(descriptor, $0, &length) == 0
            }
        }
        guard descriptor >= 0, bound, listen(descriptor, 1) == 0 else { throw POSIXError(.init(rawValue: errno) ?? .EIO) }
        port = UInt16(bigEndian: address.sin_port)
        Thread.detachNewThread {
            let connection = accept(descriptor, nil, nil)
            var request = [UInt8](), chunk = [UInt8](repeating: 0, count: 4096), reply: [UInt8]?
            while reply == nil {
                let count = recv(connection, &chunk, chunk.count, 0)
                guard count > 0 else { break }
                request += chunk[..<count]
                reply = SIPTestServer.reply(to: String(decoding: request, as: UTF8.self), answer: nil, offers: Seen(), contacts: Seen())
            }
            if let reply { _ = send(connection, reply, reply.count, 0) }
            close(connection)
            close(descriptor)
        }
    }
}

/// A list that a server's queue fills and a test reads.
final class Seen<Item: Sendable>: @unchecked Sendable {
    private let lock = NSLock()
    private var items: [Item] = []

    var all: [Item] { lock.withLock { items } }
    func add(_ item: Item) { lock.withLock { items.append(item) } }
    func clear() { lock.withLock { items = [] } }
}

/// A STUN and TURN server. It relays nothing, but gives an address to whoever asks for one with `password`, and notes who
/// asked: `binding`, or `allocate` with the user name of a request that had the right password.
final class ICETestServer: UDPServer, @unchecked Sendable {
    struct Asked: Sendable, Hashable {
        var method: String
        var user: String?
    }

    /// The address it gives; nothing is there.
    static let relayed = "192.0.2.77"
    private static let realm = "test"

    let asked: Seen<Asked>

    init(password: String) throws {
        let asked = Seen<Asked>()
        self.asked = asked
        try super.init { Self.answer(to: $0, password: password, asked: asked) }
    }

    /// The users that asked for an address with the right password; nil stands for a wrong one.
    var users: Set<String?> { Set(asked.all.filter { $0.method == "allocate" }.map(\.user)) }

    private static func number(_ bytes: ArraySlice<UInt8>) -> Int { bytes.reduce(0) { $0 << 8 | Int($1) } }
    private static func two(_ value: Int) -> [UInt8] { [UInt8(value >> 8 & 0xFF), UInt8(value & 0xFF)] }

    private static func attribute(_ type: Int, _ value: [UInt8]) -> [UInt8] {
        two(type) + two(value.count) + value + [UInt8](repeating: 0, count: (4 - value.count % 4) % 4)
    }

    /// An IPv4 address as the XOR- attributes have it.
    private static func hidden(_ address: [UInt8], _ port: Int) -> [UInt8] {
        [0, 1] + two(port ^ 0x2112) + zip(address, [0x21, 0x12, 0xA4, 0x42] as [UInt8]).map { $0 ^ $1 }
    }

    private static func signature(_ message: [UInt8], user: String, password: String) -> [UInt8] {
        // RFC 8489 14.5: over all before the attribute, with a length that ends behind it.
        let key = SymmetricKey(data: Insecure.MD5.hash(data: Data("\(user):\(realm):\(password)".utf8)))
        var signed = message
        signed.replaceSubrange(2..<4, with: two(message.count + 24 - 20))
        return Array(HMAC<Insecure.SHA1>.authenticationCode(for: signed, using: key))
    }

    private static func answer(to packet: [UInt8], password: String, asked: Seen<Asked>) -> [UInt8]? {
        guard packet.count >= 20 else { return nil }
        let transaction = Array(packet[4..<20])
        func message(_ type: Int, _ body: [UInt8]) -> [UInt8] { two(type) + two(body.count) + transaction + body }
        func refusal(_ code: Int) -> [UInt8] {
            message(
                0x0113,
                attribute(0x0009, [0, 0, UInt8(code / 100), UInt8(code % 100)])
                    + attribute(0x0014, Array(realm.utf8)) + attribute(0x0015, Array("nonce".utf8)))
        }
        let type = number(packet[0..<2])
        if type == 0x0001 {
            asked.add(Asked(method: "binding", user: nil))
            return nil
        }
        guard type == 0x0003 else { return nil }
        var user = ""
        var at = 20
        while at + 4 <= packet.count {
            let kind = number(packet[at..<at + 2]), length = number(packet[at + 2..<at + 4])
            guard at + 4 + length <= packet.count else { return nil }
            let value = Array(packet[at + 4..<at + 4 + length])
            if kind == 0x0006 { user = String(decoding: value, as: UTF8.self) }
            if kind == 0x0008 {
                let right = value == signature(Array(packet[..<at]), user: user, password: password)
                asked.add(Asked(method: "allocate", user: right ? user : nil))
                guard right else { return refusal(403) }
                // The relayed address, the caller's own (made up) and the lifetime.
                let granted = message(
                    0x0103,
                    attribute(0x0016, hidden([192, 0, 2, 77], 50_000)) + attribute(0x0020, hidden([198, 51, 100, 7], 40_000))
                        + attribute(0x000D, [0, 0, 2, 0x58]))
                let signed = signature(granted, user: user, password: password)
                var reply = granted + attribute(0x0008, signed)
                reply.replaceSubrange(2..<4, with: two(reply.count - 20))
                return reply
            }
            at += 4 + (length + 3) / 4 * 4
        }
        return refusal(401)
    }
}

/// The SIP server of one phone: it registers the phone and answers its calls with the description `answer`, or refuses them
/// with 486.
final class SIPTestServer: UDPServer, @unchecked Sendable {
    /// The descriptions of the calls the phone made.
    let offers: Seen<String>
    /// The Contact of each registration, in order.
    let contacts: Seen<String>

    init(answer: String? = nil) throws {
        let offers = Seen<String>()
        self.offers = offers
        let contacts = Seen<String>()
        self.contacts = contacts
        try super.init { Self.reply(to: String(decoding: $0, as: UTF8.self), answer: answer, offers: offers, contacts: contacts) }
    }

    fileprivate static func reply(to request: String, answer: String?, offers: Seen<String>, contacts: Seen<String>) -> [UInt8]? {
        guard let end = request.range(of: "\r\n\r\n") else { return nil }
        let lines = request[..<end.lowerBound].components(separatedBy: "\r\n")
        let start = lines[0].components(separatedBy: " ")
        guard start.count > 1, start[0] != "ACK", start[0] != "SIP/2.0" else { return nil }
        func of(_ name: String) -> [String] { lines.filter { $0.lowercased().hasPrefix(name.lowercased() + ":") } }
        if start[0] == "REGISTER" { of("Contact").forEach(contacts.add) }
        var status = "200 OK", body = ""
        if start[0] == "INVITE" {
            offers.add(String(request[end.upperBound...]))
            if let answer { body = answer } else { status = "486 Busy Here" }
        }
        var head = ["SIP/2.0 \(status)"] + of("Via") + of("From")
        head += of("To").map { $0.contains(";tag=") ? $0 : $0 + ";tag=far" }
        head += of("Call-ID") + of("CSeq") + ["Expires: 600"]
        head += start[0] == "INVITE" ? ["Contact: <\(start[1])>"] : of("Contact")
        if !body.isEmpty { head.append("Content-Type: application/sdp") }
        head.append("Content-Length: \(body.utf8.count)")
        return Array((head.joined(separator: "\r\n") + "\r\n\r\n" + body).utf8)
    }
}
