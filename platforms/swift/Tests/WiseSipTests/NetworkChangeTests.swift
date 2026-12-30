import Foundation
import Testing

@testable import WiseSip

/// A device whose network a test changes by hand.
private final class TestNetworks: @unchecked Sendable {
    private let lock = NSLock()
    private var report: (@Sendable (DeviceNetwork?) -> Void)?
    private var stops = 0

    var isWatched: Bool { lock.withLock { report != nil && stops == 0 } }
    var stopCount: Int { lock.withLock { stops } }

    var source: NetworkSource {
        { report in
            self.lock.withLock { self.report = report }
            return { self.lock.withLock { self.stops += 1 } }
        }
    }

    /// Also after the stop, as a report that was on its way comes.
    func now(_ network: DeviceNetwork?) { lock.withLock { report }?(network) }
}

/// A device that changes its network: how often the Core hears of it, and the registration that a phone sends from there.
@Suite struct NetworkChangeTests {
    private let home = DeviceNetwork(interface: "en0", addresses: ["192.168.0.7", "2001:db8::7"])
    private let mobile = DeviceNetwork(interface: "pdp_ip0", addresses: ["10.20.30.40"])

    /// How many signals each of `reports` gives.
    private func signals(_ reports: [DeviceNetwork?]) -> [Int] {
        let networks = TestNetworks(), heard = Seen<Bool>()
        let follower = NetworkFollower(networks.source) { heard.add(true) }
        defer { follower.stop() }
        return reports.map { report in
            heard.clear()
            networks.now(report)
            return heard.all.count
        }
    }

    // MARK: One signal for each change

    @Test func twoReportsOfTheSameNetworkGiveOneSignalAndANewNetworkGivesAnother() {
        #expect(signals([home, mobile, mobile, home]) == [0, 1, 0, 1])
    }

    @Test func aNetworkAfterNoneGivesASignalAlsoWhenItIsTheSame() {
        #expect(signals([home, nil, nil, home]) == [0, 0, 0, 1])
        #expect(signals([nil, home, home]) == [0, 1, 0])
    }

    @Test func anotherWiFiNetworkOnTheSameInterfaceGivesASignal() {
        let cafe = DeviceNetwork(interface: "en0", addresses: ["172.16.4.9"])
        #expect(signals([home, cafe]) == [0, 1])
    }

    @Test func aNewAddressBesideAKeptOneGivesNone() {
        let more = DeviceNetwork(interface: "en0", addresses: ["192.168.0.7", "2001:db8::8"])
        let later = DeviceNetwork(interface: "en0", addresses: ["2001:db8::8"])
        #expect(signals([home, more, later]) == [0, 0, 0])
    }

    @Test func aNetworkWithoutAnAddressYetIsNoChange() {
        let bare = DeviceNetwork(interface: "pdp_ip0", addresses: [])
        #expect(signals([home, bare, mobile]) == [0, 0, 1])
    }

    @Test func nothingIsHeardAfterTheStop() {
        let networks = TestNetworks(), heard = Seen<Bool>()
        let follower = NetworkFollower(networks.source) { heard.add(true) }
        networks.now(home)
        #expect(networks.isWatched)
        follower.stop()
        follower.stop()
        networks.now(mobile)
        #expect(networks.stopCount == 1)
        #expect(heard.all.isEmpty)
    }

    @Test func thisDeviceReportsItsNetwork() async throws {
        let reports = Seen<DeviceNetwork?>()
        let stop = systemNetworks { reports.add($0) }
        defer { stop() }
        try await until("a report") { !reports.all.isEmpty }
        for case let network? in reports.all {
            #expect(!network.interface.isEmpty)
            #expect(!network.addresses.contains { $0.hasPrefix("fe80") || $0.hasPrefix("169.254.") || $0.contains("%") }, "\(network)")
        }
    }

    // MARK: The phone

    private func account(_ port: UInt16, follows: Bool) -> Phone.Account {
        Phone.Account(user: "7", password: "pw", domain: "127.0.0.1", port: port, followsNetworkChanges: follows)
    }

    private func until(_ what: String, _ condition: @Sendable () -> Bool) async throws {
        let end = ContinuousClock.now + .seconds(20)
        while !condition() {
            guard ContinuousClock.now < end else {
                Issue.record("no \(what) within 20 s")
                throw CancellationError()
            }
            try await Task.sleep(for: .milliseconds(10))
        }
    }

    @Test func aPhoneThatFollowsTheDeviceRegistersFromItsNewNetwork() async throws {
        let sip = try SIPTestServer(), networks = TestNetworks()
        let core = try CoreBridge(config: CoreConfig(account: account(sip.port, follows: true)), networks: networks.source)
        networks.now(home)
        try await until("a registration") { !sip.contacts.all.isEmpty }
        let before = sip.contacts.all.last
        networks.now(mobile)
        try await until("a registration from another port") { sip.contacts.all.last != before }
        await core.stop()
        #expect(networks.stopCount == 1)
    }

    @Test func aPhoneThatDoesNotFollowWatchesNothing() async throws {
        let sip = try SIPTestServer(), networks = TestNetworks()
        let core = try CoreBridge(config: CoreConfig(account: account(sip.port, follows: false)), networks: networks.source)
        #expect(!networks.isWatched)
        await core.stop()
    }

    @Test(.timeLimit(.minutes(1))) func aPhoneThatDoesNotFollowStopsWhenItsConnectionIsLost() async throws {
        let server = try TCPServerThatHangsUp()
        var account = account(server.port, follows: false)
        account.transport = .tcp
        let core = try CoreBridge(config: CoreConfig(account: account))
        // The events end when the phone has stopped, and not before. One that waits for another network stops after 30 s.
        let start = ContinuousClock.now
        var registered = false
        for await event in core.events where event.registration.state == .registered { registered = true }
        #expect(registered)
        #expect(ContinuousClock.now - start < .seconds(20))
        await core.stop()
    }

    @Test func aDroppedPhoneStopsWatching() async throws {
        let sip = try SIPTestServer(), networks = TestNetworks()
        do {
            let core = try CoreBridge(config: CoreConfig(account: account(sip.port, follows: true)), networks: networks.source)
            #expect(networks.isWatched)
            _ = core
        }
        #expect(networks.stopCount == 1)
    }

    // MARK: Accounts

    @Test @MainActor func aPhoneOfSeveralAccountsRegistersFromItsNewNetwork() async throws {
        let sip = try SIPTestServer(), networks = TestNetworks()
        let accounts = try Accounts(media: .synthetic, networks: networks.source)
        try accounts.add(account(sip.port, follows: true))
        networks.now(home)
        try await until("a registration") { !sip.contacts.all.isEmpty }
        let before = sip.contacts.all.last
        networks.now(mobile)
        try await until("a registration from another port") { sip.contacts.all.last != before }
        _ = await accounts.stop()
        #expect(networks.stopCount == 1)
    }

    @Test func anAccountThatDoesNotSayStaysWhereItIs() throws {
        #expect(!Phone.Account(user: "7", password: "pw", domain: "d").followsNetworkChanges)
        let old = #"{"user":"7","password":"pw","domain":"d","port":5060,"transport":{"udp":{}},"ice":"on"}"#
        #expect(try !JSONDecoder().decode(Phone.Account.self, from: Data(old.utf8)).followsNetworkChanges)
    }

    @Test func aSavedAccountKeepsTheSettingAndShowsIt() throws {
        let account = account(5060, follows: true)
        #expect(try JSONDecoder().decode(Phone.Account.self, from: JSONEncoder().encode(account)) == account)
        #expect("\(account)".contains("followsNetworkChanges: true"))
        #expect(CoreConfig(account: account).followsNetworkChanges)
    }
}
