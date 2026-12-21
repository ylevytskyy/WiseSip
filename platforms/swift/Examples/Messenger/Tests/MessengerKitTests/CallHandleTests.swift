import Testing
@testable import MessengerKit

@Suite struct CallHandleTests {
    private final class Thing {}

    @Test func aCallKeepsItsHandleForAsLongAsItLives() {
        var mint = CallHandleMint()
        let call = Thing()
        let first = mint.handle(for: call, user: "1211")
        // An event of the old phone that was buffered across a restart still names the same object.
        _ = mint.handle(for: Thing(), user: "1211")
        #expect(mint.handle(for: call, user: "1211") == first)
    }

    @Test func differentCallsOfOneOrManyAccountsGetDifferentHandles() {
        var mint = CallHandleMint()
        let handles = [mint.handle(for: Thing(), user: "1211"), mint.handle(for: Thing(), user: "1211"),
                       mint.handle(for: Thing(), user: "1212")]
        #expect(Set(handles).count == 3)
    }

    @Test func aHandleIsNeverReusedAfterTheCallIsForgotten() {
        var mint = CallHandleMint()
        var seen = Set<CallHandleID>()
        for _ in 0..<50 {
            let call = Thing()
            #expect(seen.insert(mint.handle(for: call, user: "1211")).inserted)
            mint.forget(call)
        }
    }

    @Test func aForgottenObjectGetsANewHandleIfItComesAgain() {
        var mint = CallHandleMint()
        let call = Thing()
        let first = mint.handle(for: call, user: "1211")
        mint.forget(call)
        #expect(mint.handle(for: call, user: "1211") != first)
    }

    @Test func forgettingKeepsNoMemoryOfTheCall() {
        var mint = CallHandleMint()
        weak var weakCall: Thing?
        do {
            let call = Thing()
            weakCall = call
            _ = mint.handle(for: call, user: "1211")
            mint.forget(call)
        }
        #expect(weakCall == nil)
    }

    @Test func forgettingAnAccountsCallsDropsOnlyThatAccountsCallsAndReleasesThem() {
        var mint = CallHandleMint()
        weak var gone: Thing?
        var other: Thing? = Thing()
        var otherHandle: CallHandleID?
        var dropped: [CallHandleID] = []
        var first: CallHandleID?
        do {
            let call = Thing()
            gone = call
            first = mint.handle(for: call, user: "1211")
            otherHandle = mint.handle(for: other!, user: "1212")
            dropped = mint.forgetCalls(of: "1211")
        }
        #expect(dropped == [first!])
        #expect(gone == nil)
        // The other account's call keeps its handle.
        #expect(mint.handle(for: other!, user: "1212") == otherHandle)
        other = nil
    }
}
