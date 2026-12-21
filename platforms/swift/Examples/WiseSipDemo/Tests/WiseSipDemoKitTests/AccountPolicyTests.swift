import Foundation
import Testing
import WiseSipDemoKit

@Suite struct AccountPolicyTests {
    // MARK: registration switch

    private func switchState(
        ephemeral: Bool = false, on: Set<UUID> = [], withCall: Set<UUID> = []
    ) -> SwitchState {
        SwitchState(isEphemeralCLISession: ephemeral, switchedOn: on, withCall: withCall)
    }

    @Test func switchEphemeralRefusesEverything() {
        let id = UUID()
        let s = switchState(ephemeral: true, on: [id])
        #expect(RegistrationPolicy.decide(.setRegister(id, on: true), in: s) == .refuse(.ephemeralCLISession))
        #expect(RegistrationPolicy.decide(.save(id), in: s) == .refuse(.ephemeralCLISession))
        #expect(RegistrationPolicy.decide(.delete(id), in: s) == .refuse(.ephemeralCLISession))
        #expect(RegistrationPolicy.canModify(profileID: id, in: s) == false)
        #expect(RegistrationPolicy.canModify(profileID: nil, in: s) == false)
    }

    @Test func switchTableTwoAccountsOnlyTheOneWithACallIsRefused() {
        let busy = UUID(), idle = UUID(), off = UUID()
        let s = switchState(on: [busy, idle], withCall: [busy])
        #expect(RegistrationPolicy.decide(.setRegister(busy, on: false), in: s) == .refuse(.callInProgress))
        #expect(RegistrationPolicy.decide(.save(busy), in: s) == .refuse(.callInProgress))
        #expect(RegistrationPolicy.decide(.delete(busy), in: s) == .refuse(.callInProgress))
        #expect(RegistrationPolicy.canModify(profileID: busy, in: s) == false)

        #expect(RegistrationPolicy.decide(.setRegister(idle, on: false), in: s) == .apply(.unregister))
        #expect(RegistrationPolicy.decide(.save(idle), in: s) == .apply(.reregister))
        #expect(RegistrationPolicy.decide(.delete(idle), in: s) == .apply(.unregister))
        #expect(RegistrationPolicy.canModify(profileID: idle, in: s))

        #expect(RegistrationPolicy.decide(.setRegister(off, on: true), in: s) == .apply(.reregister))
        #expect(RegistrationPolicy.decide(.save(off), in: s) == .apply(.none))
        #expect(RegistrationPolicy.decide(.save(nil), in: s) == .apply(.none))
        #expect(RegistrationPolicy.decide(.delete(off), in: s) == .apply(.none))
        #expect(RegistrationPolicy.canModify(profileID: nil, in: s))
    }
}
