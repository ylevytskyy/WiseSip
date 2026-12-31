import Darwin
import Foundation
import Network

/// The network that the device uses now: the name of its interface, and the addresses the device has there.
struct DeviceNetwork: Equatable, Sendable {
    var interface: String
    var addresses: Set<String>

    /// Another Wi-Fi network has the same interface, but as a rule none of the addresses; one network can change some of its own.
    /// A change to a network that gave the device the same address goes unseen, unless the system reports a loss in between.
    fileprivate func isSame(as other: DeviceNetwork) -> Bool {
        interface == other.interface && !addresses.isDisjoint(with: other.addresses)
    }
}

/// What reports the network of the device, now and at every change (nil: none), one report at a time, until the closure
/// that it returned is called.
typealias NetworkSource = @Sendable (_ report: @escaping @Sendable (DeviceNetwork?) -> Void) -> @Sendable () -> Void

/// Turns the reports of a `NetworkSource` into one signal for each change of the device's network. The first network is the
/// one the phone started on, so it gives none.
final class NetworkFollower: @unchecked Sendable {
    private final class State: @unchecked Sendable {
        private let lock = NSLock()
        private var last: DeviceNetwork?
        private var wasLost = false
        private var stopped = false

        /// Whether the phone must hear of `report`.
        func isChange(_ report: DeviceNetwork?) -> Bool {
            lock.withLock {
                guard !stopped else { return false }
                guard let report else {
                    wasLost = true
                    return false
                }
                // Not usable yet: its addresses come with another report.
                guard !report.addresses.isEmpty else { return false }
                let isChange = wasLost || last.map { !report.isSame(as: $0) } ?? false
                last = report
                wasLost = false
                return isChange
            }
        }

        /// False when it had stopped before.
        func stop() -> Bool {
            lock.withLock {
                defer { stopped = true }
                return !stopped
            }
        }
    }

    private let state = State()
    private let stopSource: @Sendable () -> Void

    /// `changed` is called on the thread of the source; it must not wait.
    init(_ source: NetworkSource, changed: @escaping @Sendable () -> Void) {
        let state = state
        stopSource = source { if state.isChange($0) { changed() } }
    }

    deinit { stop() }

    /// No signal begins after it. It waits for nothing.
    func stop() {
        if state.stop() { stopSource() }
    }
}

/// The network of this device, as the system chooses it for new connections.
let systemNetworks: NetworkSource = { report in
    let monitor = NWPathMonitor()
    monitor.pathUpdateHandler = { path in
        guard path.status == .satisfied, let interface = path.availableInterfaces.first?.name else { return report(nil) }
        report(DeviceNetwork(interface: interface, addresses: addresses(of: interface)))
    }
    monitor.start(queue: DispatchQueue(label: "org.wisesip.networks"))
    return { monitor.cancel() }
}

/// The addresses of an interface, without the link-local ones: those can stay the same in another network.
private func addresses(of interface: String) -> Set<String> {
    var list: UnsafeMutablePointer<ifaddrs>?
    guard getifaddrs(&list) == 0 else { return [] }
    defer { freeifaddrs(list) }
    var found: Set<String> = []
    for entry in sequence(first: list, next: { $0?.pointee.ifa_next }) {
        guard let entry = entry?.pointee, String(cString: entry.ifa_name) == interface, let address = entry.ifa_addr,
            [AF_INET, AF_INET6].contains(Int32(address.pointee.sa_family))
        else { continue }
        var text = [CChar](repeating: 0, count: Int(NI_MAXHOST))
        guard getnameinfo(address, socklen_t(address.pointee.sa_len), &text, socklen_t(text.count), nil, 0, NI_NUMERICHOST) == 0
        else { continue }
        let name = String(decoding: text.prefix { $0 != 0 }.map(UInt8.init(bitPattern:)), as: UTF8.self)
        if !name.hasPrefix("169.254."), !name.lowercased().hasPrefix("fe80:") { found.insert(name) }
    }
    return found
}
