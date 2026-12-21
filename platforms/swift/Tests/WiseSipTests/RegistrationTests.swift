import CWiseSip
import Foundation
import Testing

@testable import WiseSip

@MainActor private func settle(_ until: @MainActor () -> Bool) async {
    for _ in 0..<200 {
        if until() { return }
        try? await Task.sleep(for: .milliseconds(5))
    }
}

@MainActor @Suite struct RegistrationTests {
    @Test func aStoppedEventAfterFailedKeepsTheFailure() async throws {
        let core = FakeCore()
        let phone = Phone(core: core)
        core.send(.registration(.failed, status: 403, reason: "Forbidden"))
        core.send(CoreEvent(kind: .stopped, registration: CoreRegistration(state: .stopped)))
        await settle { phone.registration != .registering }
        try? await Task.sleep(for: .milliseconds(100))
        #expect(phone.registration == .failed(status: 403, reason: "Forbidden"))
    }

    @Test func aStoppedRegistrationStateAfterLostKeepsTheLoss() async throws {
        let core = FakeCore()
        let phone = Phone(core: core)
        core.send(.registration(.registered, expires: 300))
        await settle { phone.registration == .registered(expires: 300) }
        core.send(.registration(.lost, reason: "no answer"))
        core.send(.registration(.stopped))
        try? await Task.sleep(for: .milliseconds(100))
        #expect(phone.registration == .lost(reason: "no answer"))
    }

    @Test func stoppingARegisteredPhoneShowsStopped() async throws {
        let core = FakeCore()
        let phone = Phone(core: core)
        core.send(.registration(.registered, expires: 300))
        await settle { phone.registration == .registered(expires: 300) }
        await phone.stop()
        #expect(phone.registration == .stopped)
    }

    @Test func anUnknownRegistrationStateKeepsThePreviousOne() async throws {
        let core = FakeCore()
        let phone = Phone(core: core)
        core.send(.registration(.registered, expires: 300))
        await settle { phone.registration == .registered(expires: 300) }
        core.send(.registration(.unknown(77)))
        try? await Task.sleep(for: .milliseconds(100))
        #expect(phone.registration == .registered(expires: 300))
    }

    @Test(arguments: [WS_EVENT_MESSAGE_SENT, WS_EVENT_MESSAGE_FAILED, WS_EVENT_MESSAGE_RECEIVED])
    func aMessageEventIsNamedAndChangesNothing(kind: Int) async throws {
        var registration = WsRegistration()
        registration.struct_size = UInt32(MemoryLayout<WsRegistration>.size)
        registration.state = Int32(WS_REG_REGISTERED)
        registration.expires_s = 300
        let copy = withUnsafePointer(to: &registration) { pointer in
            var raw = WsEvent()
            raw.struct_size = UInt32(MemoryLayout<WsEvent>.size)
            raw.kind = Int32(kind)
            raw.registration = pointer
            raw.message_id = 7
            return CoreEvent(raw)
        }
        let named: [Int: CoreEventKind] = [
            Int(WS_EVENT_MESSAGE_SENT): .messageSent, Int(WS_EVENT_MESSAGE_FAILED): .messageFailed,
            Int(WS_EVENT_MESSAGE_RECEIVED): .messageReceived,
        ]
        #expect(copy.kind == named[kind])
        #expect(copy.call == nil)

        let core = FakeCore()
        let phone = Phone(core: core)
        core.send(.registration(.registered, expires: 300))
        await settle { phone.registration == .registered(expires: 300) }
        core.send(copy)
        try? await Task.sleep(for: .milliseconds(100))
        #expect(phone.registration == .registered(expires: 300))
    }

    @Test func anAccountSavedBeforeTLSDecodesWithoutACAFile() throws {
        let old = #"{"user":"1201","password":"pw","domain":"pbx.example","port":5060,"transport":{"udp":{}}}"#
        let account = try JSONDecoder().decode(Phone.Account.self, from: Data(old.utf8))
        #expect(account.caFile == nil)
        #expect(account.transport == .udp)
        #expect(account.user == "1201")
    }

    @Test func anAccountWithoutAPortTakesTheDefaultOfItsTransport() {
        func port(_ transport: Phone.Transport) -> UInt16 {
            Phone.Account(user: "7", password: "pw", domain: "d", transport: transport).port
        }
        #expect(port(.tls) == 5061)
        #expect(port(.udp) == 5060)
        #expect(port(.tcp) == 5060)
        #expect(Phone.Account(user: "7", password: "pw", domain: "d").port == 5060)
    }

    @Test func anExplicitPortIsKeptOnEveryTransport() {
        for transport in [Phone.Transport.udp, .tcp, .tls] {
            for port: UInt16 in [0, 5060, 5061, 5070] {
                let account = Phone.Account(user: "7", password: "pw", domain: "d", port: port, transport: transport)
                #expect(account.port == port)
            }
        }
    }

    @Test func anAccountSavedBeforeTheDefaultPortKeepsEveryField() throws {
        let old =
            #"{"user":"1201","password":"pw","domain":"pbx.example","port":5060,"transport":{"tls":{}},"outboundProxy":"p:5071","caFile":"/ca.pem"}"#
        let account = try JSONDecoder().decode(Phone.Account.self, from: Data(old.utf8))
        #expect(account.port == 5060)
        #expect(account.transport == .tls)
        #expect(account.outboundProxy == "p:5071")
        #expect(account.caFile == "/ca.pem")
        #expect(account.user == "1201" && account.password == "pw" && account.domain == "pbx.example")
    }

    @Test func aTLSAccountWithACAFileSurvivesCodable() throws {
        let account = Phone.Account(
            user: "1201", password: "pw", domain: "pbx.example", port: 0, transport: .tls, caFile: "/etc/ca.pem")
        let again = try JSONDecoder().decode(Phone.Account.self, from: JSONEncoder().encode(account))
        #expect(again == account)
        #expect(again.transport == .tls)
        #expect(again.caFile == "/etc/ca.pem")
    }

    @Test func theCoreConfigOfAnAccountMapsEachTransport() {
        func transport(_ transport: Phone.Transport) -> CoreConfig.Transport {
            CoreConfig(account: Phone.Account(user: "7", password: "pw", domain: "d", transport: transport)).transport
        }
        #expect(transport(.udp) == .udp)
        #expect(transport(.tcp) == .tcp)
        #expect(transport(.tls) == .tls)
    }

    @Test func theCoreConfigOfATLSAccountKeepsPortZeroAndTheCAFile() {
        let account = Phone.Account(
            user: "7", password: "pw", domain: "d", port: 0, transport: .tls, outboundProxy: "p:5071",
            caFile: "/etc/ca.pem")
        let config = CoreConfig(account: account, toneHz: 440)
        #expect(config.transport == .tls)
        #expect(config.port == 0)
        #expect(config.caFile == "/etc/ca.pem")
        #expect(config.user == "7" && config.domain == "d" && config.outboundProxy == "p:5071")
        #expect(config.toneHz == 440)
    }

    @Test func registerThrowsTheStatusAndReasonOfTheFailureEvenWhenStoppedFollows() async throws {
        let core = FakeCore()
        let phone = Phone(core: core)
        core.send(.registration(.failed, status: 403, reason: "Forbidden"))
        core.send(CoreEvent(kind: .stopped, registration: CoreRegistration(state: .stopped)))
        do {
            _ = try await Phone.registered(phone)
            Issue.record("register returned a phone")
        } catch {
            #expect(error as? RegistrationFailure == RegistrationFailure(status: 403, reason: "Forbidden"))
        }
        #expect(core.commands.contains(.stop))
    }

    @Test func registerThrowsTheReasonOfALostRegistration() async throws {
        let core = FakeCore()
        let phone = Phone(core: core)
        core.send(.registration(.lost, reason: "no answer"))
        do {
            _ = try await Phone.registered(phone)
            Issue.record("register returned a phone")
        } catch {
            #expect(error as? RegistrationFailure == RegistrationFailure(status: nil, reason: "no answer"))
        }
    }
}
