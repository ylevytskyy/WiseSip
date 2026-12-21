import Foundation
import Testing

@testable import WiseSip

/// Printing an account, or an Accounts event that carries one, never shows its password (a failing test's output once did).
@MainActor struct AccountDescriptionTests {
    @Test func theOutputOfAnAccountAndOfItsEventLeavesThePasswordOut() {
        let account = Phone.Account(user: "1111", password: "s3cret-pw", domain: "pbx.test", port: 5070)
        let event = Accounts.Event(account: account, kind: .registration(.registered(expires: 60)))
        var dumped = ""
        dump(event, to: &dumped)
        let outputs = [
            String(describing: account), String(reflecting: account),
            String(describing: event), String(reflecting: event), dumped,
        ]
        for output in outputs {
            #expect(!output.contains("s3cret-pw"), "the password is shown: \(output)")
            #expect(output.contains("1111") && output.contains("pbx.test"), "the account is not named: \(output)")
        }
    }
}
