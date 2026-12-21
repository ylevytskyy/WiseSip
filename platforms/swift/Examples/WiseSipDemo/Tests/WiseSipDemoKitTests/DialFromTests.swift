import Foundation
import Testing
@testable import WiseSipDemoKit

@Suite struct DialFromTests {
    private let alice = AccountProfile(user: "1171", domain: "pbx.test", register: true)
    private let bob = AccountProfile(user: "1172", domain: "pbx.test", register: true)

    @Test func anAccountsKeyIsUserAtDomain() {
        #expect(accountKey(user: "1171", domain: "pbx.test") == "1171@pbx.test")
    }

    @Test func theChosenAccountWinsWhileItHasASession() {
        let key = DialFrom.key(chosen: "1172@pbx.test", switchedOn: [alice, bob], sessions: ["1171@pbx.test", "1172@pbx.test"])
        #expect(key == "1172@pbx.test")
    }

    @Test func withNoChoiceTheFirstSwitchedOnProfileInListOrderWinsOverSessionOrder() {
        let key = DialFrom.key(chosen: nil, switchedOn: [bob, alice], sessions: ["1171@pbx.test", "1172@pbx.test"])
        #expect(key == "1172@pbx.test")
    }

    @Test func withNoChoiceAProfileWithoutASessionIsSkipped() {
        let key = DialFrom.key(chosen: nil, switchedOn: [bob, alice], sessions: ["1171@pbx.test"])
        #expect(key == "1171@pbx.test")
    }

    @Test func aCommandLineAccountWithNoProfileCanBeChosen() {
        let key = DialFrom.key(chosen: "1173@pbx.test", switchedOn: [alice], sessions: ["1171@pbx.test", "1173@pbx.test"])
        #expect(key == "1173@pbx.test")
    }

    @Test func aChosenAccountThatIsOffFallsToTheFirstSession() {
        let key = DialFrom.key(chosen: "1174@pbx.test", switchedOn: [bob, alice], sessions: ["1171@pbx.test", "1172@pbx.test"])
        #expect(key == "1171@pbx.test")
    }

    @Test func withNoSessionThereIsNoAccountToCallFrom() {
        #expect(DialFrom.key(chosen: "1171@pbx.test", switchedOn: [alice], sessions: []) == nil)
    }

    @Test func deletingTheChosenAccountClearsTheChoice() {
        #expect(DialFrom.afterDeleting(bob, chosen: "1172@pbx.test") == nil)
    }

    @Test func deletingAnotherAccountKeepsTheChoice() {
        #expect(DialFrom.afterDeleting(alice, chosen: "1172@pbx.test") == "1172@pbx.test")
    }
}
