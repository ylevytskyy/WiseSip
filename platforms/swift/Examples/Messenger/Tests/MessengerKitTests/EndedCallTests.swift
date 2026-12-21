import Foundation
import SwiftData
import Testing
import WiseSip
@testable import MessengerKit

/// The ended call stays on the screen for a moment, so its reason can be read.
@Suite @MainActor struct EndedCallTests {
    /// The hold's timer, fired by the test.
    final class Timer {
        var waits: [(seconds: TimeInterval, action: @MainActor () -> Void)] = []
        @MainActor func fireFirst() throws { try #require(waits.first).action() }
    }

    private struct Rig {
        let calls: FakeCalls
        let timer: Timer
        let context: ModelContext
        let center: CallCenter
    }

    private func rig() throws -> Rig {
        let container = try ModelContainer(
            for: AccountProfile.self, Chat.self, ChatMessage.self, CallRecord.self,
            configurations: ModelConfiguration(isStoredInMemoryOnly: true))
        let context = ModelContext(container), calls = FakeCalls(), timer = Timer()
        let center = CallCenter(calls: calls, context: context, clock: { Date() }, after: { timer.waits.append(($0, $1)) })
        return Rig(calls: calls, timer: timer, context: context, center: center)
    }

    private let id = CallHandleID("c1"), next = CallHandleID("c2")

    /// A call dialled to 1212 that the far end refused.
    private func refused() async throws -> Rig {
        let rig = try rig()
        rig.calls.nextID = id
        try await rig.center.call("1212", from: "1211", video: false)
        rig.center.handle(.callChanged(user: "1211", id, .ended(answered: false)))
        return rig
    }

    @Test func anEndedCallStaysOnTheScreenForThreeSecondsThenGoes() async throws {
        let rig = try await refused()
        #expect(rig.center.ended == id && rig.center.shown == id)
        #expect(rig.center.active == nil)
        #expect(rig.calls.released.isEmpty)
        #expect(rig.timer.waits.map(\.seconds) == [3])
        try rig.timer.fireFirst()
        #expect(rig.center.ended == nil && rig.center.shown == nil)
        #expect(rig.calls.released == [id])
    }

    @Test func anAnsweredIncomingCallIsHeldToo() throws {
        let rig = try rig()
        rig.calls.peers[id] = "1213"
        rig.center.handle(.incoming(user: "1211", id))
        try rig.center.answer(id, video: false)
        rig.center.handle(.callChanged(user: "1211", id, .ended(answered: true)))
        #expect(rig.center.ended == id)
    }

    @Test func aCallThatNeverLeftItsRingingScreenClosesAtOnce() throws {
        let rig = try rig()
        rig.calls.peers[id] = "1213"
        rig.center.handle(.incoming(user: "1211", id))
        rig.center.handle(.callChanged(user: "1211", id, .ended(answered: false)))
        #expect(rig.center.shown == nil)
        #expect(rig.calls.released == [id])
        #expect(rig.timer.waits.isEmpty)
    }

    @Test func theUserClosesItBeforeItsTimeAndTheOldTimerDoesNothing() async throws {
        let rig = try await refused()
        rig.center.dismissEnded()
        #expect(rig.center.shown == nil)
        #expect(rig.calls.released == [id])
        rig.calls.nextID = next
        try await rig.center.call("1214", from: "1211", video: false)
        rig.center.handle(.callChanged(user: "1211", next, .ended(answered: false)))
        try rig.timer.fireFirst()
        #expect(rig.center.ended == next, "the first call's timer closed the second call's screen")
    }

    @Test func aNewIncomingCallReplacesItAtOnceAndCanBeAnswered() async throws {
        let rig = try await refused()
        rig.calls.peers[next] = "1213"
        rig.center.handle(.incoming(user: "1211", next))
        #expect(rig.center.ringing == next && rig.center.shown == next)
        #expect(rig.center.ended == nil)
        #expect(rig.calls.released == [id])
        try rig.center.answer(next, video: false)
        try rig.timer.fireFirst()
        #expect(rig.center.active == next && rig.center.shown == next)
        #expect(rig.calls.released == [id])
    }

    @Test func aCallThatWaitedRingsAtOnceInsteadOfTheEndedScreen() async throws {
        let rig = try rig()
        rig.calls.nextID = id
        rig.calls.peers[next] = "1213"
        try await rig.center.call("1212", from: "1211", video: false)
        rig.center.handle(.incoming(user: "1211", next))
        rig.center.handle(.callChanged(user: "1211", id, .ended(answered: true)))
        #expect(rig.center.shown == next && rig.center.ended == nil)
        #expect(rig.calls.released == [id])
    }

    @Test func dialingDuringItShowsTheNewCall() async throws {
        let rig = try await refused()
        rig.calls.nextID = next
        try await rig.center.call("1212", from: "1211", video: false)
        #expect(rig.center.active == next && rig.center.ended == nil)
        #expect(rig.calls.released == [id])
    }

    @Test func aSecondEndEventOfTheHeldCallChangesNothing() async throws {
        let rig = try await refused()
        rig.center.handle(.callChanged(user: "1211", id, .ended(answered: false)))
        #expect(rig.center.ended == id)
        #expect(rig.calls.released.isEmpty)
        #expect(rig.timer.waits.count == 1)
    }

    @Test func theEndOfACallTheCentreNeverKnewReleasesIt() throws {
        let rig = try rig()
        rig.center.handle(.callChanged(user: "1211", id, .ended(answered: false)))
        #expect(rig.calls.released == [id])
        #expect(rig.center.shown == nil)
    }

    @Test func aCallWhoseOnlyEventBeforeDialReturnsIsItsEndDoesNotBlockTheNext() async throws {
        let rig = try rig()
        rig.calls.nextID = id
        rig.calls.onDial = { rig.center.handle(.callChanged(user: "1211", self.id, .ended(answered: false))) }
        try await rig.center.call("1212", from: "1211", video: false)
        #expect(rig.center.active == nil)
        rig.calls.onDial = nil
        rig.calls.nextID = next
        try await rig.center.call("1212", from: "1211", video: false)
        #expect(rig.center.active == next)
    }

    @Test func aWaitingCallRingsAgainWhenTheDialledOneEndsBeforeDialReturns() async throws {
        let rig = try rig()
        rig.calls.peers[next] = "1213"
        rig.center.handle(.incoming(user: "1211", next))
        rig.calls.nextID = id
        rig.calls.onDial = { rig.center.handle(.callChanged(user: "1211", self.id, .ended(answered: false))) }
        try await rig.center.call("1212", from: "1211", video: false)
        #expect(rig.center.ringing == next && rig.center.shown == next)
    }

    @Test func closingTheCallWindowHangsUpAndShowsNoEndedScreen() async throws {
        let rig = try rig()
        rig.calls.nextID = id
        try await rig.center.call("1212", from: "1211", video: false)
        rig.center.closeShown()
        #expect(rig.calls.hungUp == [id])
        rig.center.handle(.callChanged(user: "1211", id, .ended(answered: false)))
        #expect(rig.center.shown == nil)
        #expect(rig.calls.released == [id])
    }

    @Test func closingTheWindowOfAnEndedCallEndsTheHoldAndHangsUpNothing() async throws {
        let rig = try await refused()
        rig.center.closeShown()
        #expect(rig.center.shown == nil)
        #expect(rig.calls.hungUp.isEmpty)
    }

    @Test func hangingUpWhileTheEndedScreenIsUpHangsUpNothing() async throws {
        let rig = try await refused()
        try rig.center.hangUpShown()
        #expect(rig.calls.hungUp.isEmpty)
    }

    @Test func theScreensGetTheContactsNameAlsoAfterTheEnd() async throws {
        let rig = try rig()
        let sam = Chat(accountUser: "1211", peer: "1213")
        sam.name = "Sam"
        rig.context.insert(sam)
        rig.calls.peers = [id: "1213", next: "1214"]
        rig.center.handle(.incoming(user: "1211", id))
        #expect(rig.center.contactName(of: id) == "Sam")
        try rig.center.answer(id, video: false)
        rig.center.handle(.incoming(user: "1211", next))
        #expect(rig.center.contactName(of: next) == nil)
        rig.center.handle(.callChanged(user: "1211", next, .ended(answered: false)))
        rig.calls.peers[id] = nil
        rig.center.handle(.callChanged(user: "1211", id, .ended(answered: true)))
        #expect(rig.center.ended == id && rig.center.contactName(of: id) == "Sam")
    }

    /// That the adapter keeps the call at its `.ended` event is the live gate's to show (`MESSENGER screen call-ended`): a
    /// `CallEnd` cannot be made outside the SDK.
    @Test func theAdapterDropsTheSdkCallWhenItIsReleased() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent("messenger-ended-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: directory) }
        let model = try AppModel(dataDirectory: directory, secrets: MemorySecrets(), media: .synthetic)
        weak var gone: Call?
        let id: CallHandleID
        do {
            let call = Call.preview(state: .active, remote: "1212")
            gone = call
            id = model.backend.remember(call, user: "1211")
            #expect(model.calls.call(for: id) === call)
        }
        #expect(gone != nil)
        model.calls.release(id)
        #expect(model.calls.call(for: id) == nil)
        #expect(gone == nil)
        await model.stop()
    }
}
