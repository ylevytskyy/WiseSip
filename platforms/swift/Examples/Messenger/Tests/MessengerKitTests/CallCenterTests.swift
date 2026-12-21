import Foundation
import SwiftData
import Testing
@testable import MessengerKit

@Suite @MainActor struct CallCenterTests {
    /// A clock the test moves.
    final class Clock: @unchecked Sendable {
        var now = Date(timeIntervalSince1970: 1_000_000)
        func advance(_ seconds: TimeInterval) { now = now.addingTimeInterval(seconds) }
    }

    private func rig() throws -> (FakeCalls, ModelContext, Clock, CallCenter) {
        let container = try ModelContainer(
            for: AccountProfile.self, Chat.self, ChatMessage.self, CallRecord.self,
            configurations: ModelConfiguration(isStoredInMemoryOnly: true))
        let context = ModelContext(container)
        let calls = FakeCalls()
        let clock = Clock()
        return (calls, context, clock, CallCenter(calls: calls, context: context, clock: { clock.now }))
    }

    private func records(_ context: ModelContext) throws -> [CallRecord] {
        try context.fetch(FetchDescriptor<CallRecord>(sortBy: [SortDescriptor(\.start)]))
    }

    private let id = CallHandleID("c1")

    // 1
    @Test func anOutgoingVideoCallThatIsActiveFor65SecondsIsOneOutgoingVideoRecordOf65Seconds() async throws {
        let (calls, context, clock, center) = try rig()
        calls.nextID = id
        try await center.call("1212", from: "1211", video: true)
        center.handle(.callChanged(user: "1211", id, .connecting))
        center.handle(.callChanged(user: "1211", id, .ringing))
        clock.advance(5)
        center.handle(.callChanged(user: "1211", id, .active))
        clock.advance(65)
        center.handle(.callChanged(user: "1211", id, .ended(answered: true)))
        center.handle(.callChanged(user: "1211", id, .ended(answered: true)))
        let all = try records(context)
        #expect(all.count == 1)
        let record = try #require(all.first)
        #expect(record.direction == .outgoing)
        #expect(record.video)
        #expect(record.duration == 65)
        #expect(record.accountUser == "1211")
        #expect(record.peer == "1212")
    }

    @Test func anIncomingCallThatEndsUnansweredIsMissedAndAnAnsweredOneIsIncomingWithItsDuration() throws {
        let (calls, context, clock, center) = try rig()
        let missed = CallHandleID("m"), taken = CallHandleID("t")
        calls.peers = [missed: "1213", taken: "1214"]
        calls.videos = [missed]
        center.handle(.incoming(user: "1211", missed))
        clock.advance(8)
        center.handle(.callChanged(user: "1211", missed, .ended(answered: false)))
        center.handle(.incoming(user: "1211", taken))
        clock.advance(2)
        center.handle(.callChanged(user: "1211", taken, .active))
        clock.advance(30)
        center.handle(.callChanged(user: "1211", taken, .ended(answered: true)))
        let all = try records(context)
        #expect(all.count == 2)
        let first = try #require(all.first { $0.peer == "1213" }), second = try #require(all.first { $0.peer == "1214" })
        #expect(first.direction == .missed)
        #expect(first.video)
        #expect(!second.video)
        #expect(first.duration == 0)
        #expect(second.direction == .incoming)
        #expect(second.duration == 30)
    }

    @Test func anOutgoingCallThatNobodyAnswersIsAnOutgoingRecordOfNoSeconds() async throws {
        let (calls, context, clock, center) = try rig()
        calls.nextID = id
        try await center.call("1212", from: "1211", video: false)
        clock.advance(20)
        center.handle(.callChanged(user: "1211", id, .ended(answered: false)))
        let record = try #require(try records(context).first)
        #expect(record.direction == .outgoing)
        #expect(!record.video)
        #expect(record.duration == 0)
    }

    // 2
    @Test func callBackDialsTheSamePeerFromTheSameAccountWithTheSameKind() async throws {
        let (calls, context, _, center) = try rig()
        let video = CallRecord(accountUser: "1211", peer: "1212", direction: .missed, video: true, start: Date(), duration: 0)
        let voice = CallRecord(accountUser: "1213", peer: "1214", direction: .incoming, video: false, start: Date(), duration: 9)
        context.insert(video)
        context.insert(voice)
        calls.nextID = id
        try await center.callBack(video)
        center.handle(.callChanged(user: "1211", id, .ended(answered: false)))
        try await center.callBack(voice)
        #expect(calls.dialed == [.init(user: "1211", peer: "1212", video: true), .init(user: "1213", peer: "1214", video: false)])
    }

    // 3
    @Test func anIncomingCallRingsThenIsActiveAfterAnswerAndBothClearWhenItEnds() throws {
        let (calls, _, _, center) = try rig()
        calls.peers[id] = "1213"
        #expect(center.ringing == nil && center.active == nil)
        center.handle(.incoming(user: "1211", id))
        #expect(center.ringing == id)
        #expect(center.active == nil)
        try center.answer(id, video: true)
        #expect(calls.answered == [id] && calls.answeredWithVideo == [true])
        #expect(center.active == id)
        #expect(center.ringing == nil)
        center.handle(.callChanged(user: "1211", id, .ended(answered: true)))
        #expect(center.ringing == nil)
        #expect(center.active == nil)
    }

    @Test func aCallAnsweredOnTheSdkScreenMovesFromRingingToActiveByItsEvent() throws {
        let (calls, _, _, center) = try rig()
        calls.peers[id] = "1213"
        center.handle(.incoming(user: "1211", id))
        center.handle(.callChanged(user: "1211", id, .active))
        #expect(center.ringing == nil)
        #expect(center.active == id)
    }

    @Test func aRefusedAnswerLeavesTheCallRinging() throws {
        let (calls, _, _, center) = try rig()
        calls.peers[id] = "1213"
        calls.answerError = CocoaError(.fileNoSuchFile)
        center.handle(.incoming(user: "1211", id))
        #expect(throws: (any Error).self) { try center.answer(id, video: false) }
        #expect(center.ringing == id)
        #expect(center.active == nil)
    }

    @Test func aCallShowsAsActiveFromTheMomentItIsDialled() async throws {
        let (calls, _, _, center) = try rig()
        calls.nextID = id
        try await center.call("1212", from: "1211", video: false)
        #expect(center.active == id)
        #expect(center.ringing == nil)
    }

    @Test func aCallThatEndsBeforeDialReturnsLeavesNothingActive() async throws {
        let (calls, context, _, center) = try rig()
        calls.nextID = id
        calls.peers[id] = "1212"
        // The SDK's events can pass the dial's return: the call is already over when `call` resumes.
        calls.onDial = {
            center.handle(.callChanged(user: "1211", self.id, .connecting))
            center.handle(.callChanged(user: "1211", self.id, .ended(answered: false)))
        }
        try await center.call("1212", from: "1211", video: false)
        #expect(center.active == nil)
        #expect(try records(context).count == 1)
    }

    @Test func aCallOfNoKnownBeginningWritesNoRecord() throws {
        let (_, context, _, center) = try rig()
        center.handle(.callChanged(user: "1211", CallHandleID("x"), .ended(answered: false)))
        #expect(try records(context).isEmpty)
    }

    @Test func theMemoryOfEndedCallsIsBounded() throws {
        let (_, _, _, center) = try rig()
        for number in 0..<(CallCenter.finishedLimit + 50) {
            let id = CallHandleID("n\(number)")
            center.handle(.callChanged(user: "1211", id, .connecting))
            center.handle(.callChanged(user: "1211", id, .ended(answered: false)))
        }
        #expect(center.finishedCount == CallCenter.finishedLimit)
        // The newest ended call is still remembered: a late event does not bring it back.
        let last = CallHandleID("n\(CallCenter.finishedLimit + 49)")
        center.handle(.callChanged(user: "1211", last, .connecting))
        #expect(center.active == nil)
    }

    // one call at a time
    @Test func anIncomingCallDuringAnActiveOneDoesNotRingAndIsMissedWhenItEnds() async throws {
        let (calls, context, _, center) = try rig()
        let waiting = CallHandleID("w")
        calls.nextID = id
        calls.peers[waiting] = "1213"
        try await center.call("1212", from: "1211", video: false)
        center.handle(.callChanged(user: "1211", id, .active))
        center.handle(.incoming(user: "1211", waiting))
        #expect(center.ringing == nil)
        #expect(center.active == id)
        center.handle(.callChanged(user: "1211", waiting, .ended(answered: false)))
        #expect(center.active == id)
        let missed = try #require(try records(context).first { $0.peer == "1213" })
        #expect(missed.direction == .missed)
    }

    @Test func dialingWhileACallIsActiveThrowsAndDialsNothing() async throws {
        let (calls, _, _, center) = try rig()
        calls.nextID = id
        try await center.call("1212", from: "1211", video: false)
        await #expect(throws: CallCenterError.busy) { try await center.call("1214", from: "1211", video: true) }
        #expect(calls.dialed.count == 1)
        #expect(center.active == id)
    }

    @Test func whenTheActiveCallEndsTheOldestWaitingCallRingsNext() async throws {
        let (calls, _, _, center) = try rig()
        // Ids chosen so that neither dictionary order nor sorted order is the arrival order.
        let first = CallHandleID("z-first"), second = CallHandleID("a-second"), third = CallHandleID("m-third")
        calls.nextID = id
        calls.peers = [first: "1213", second: "1214", third: "1215"]
        try await center.call("1212", from: "1211", video: false)
        center.handle(.incoming(user: "1211", first))
        center.handle(.incoming(user: "1211", second))
        center.handle(.incoming(user: "1211", third))
        #expect(center.ringing == nil)
        center.handle(.callChanged(user: "1211", id, .ended(answered: true)))
        #expect(center.active == nil)
        #expect(center.ringing == first)
        center.handle(.callChanged(user: "1211", first, .ended(answered: false)))
        #expect(center.ringing == second)
    }

    @Test func closingTheCallWindowHangsUpTheActiveCallOtherwiseDeclinesTheRingingOne() async throws {
        let (calls, _, _, center) = try rig()
        let waiting = CallHandleID("w")
        calls.nextID = id
        calls.peers[waiting] = "1213"
        try center.hangUpShown()
        #expect(calls.hungUp.isEmpty)
        center.handle(.incoming(user: "1211", waiting))
        #expect(center.shown == waiting)
        try center.hangUpShown()
        #expect(calls.hungUp == [waiting])
        center.handle(.callChanged(user: "1211", waiting, .ended(answered: false)))
        try await center.call("1212", from: "1211", video: false)
        center.handle(.incoming(user: "1211", CallHandleID("w2")))
        #expect(center.shown == id)
        try center.hangUpShown()
        #expect(calls.hungUp == [waiting, id])
    }

    @Test func aDurationIsShownAsMinutesAndSeconds() {
        #expect(CallCenter.durationText(0) == "0:00")
        #expect(CallCenter.durationText(65) == "1:05")
        #expect(CallCenter.durationText(3_725) == "1:02:05")
    }

    @Test func aDialThatFailsWhileACallRingsLetsThatCallRingAgain() async throws {
        let (calls, _, _, center) = try rig()
        let waiting = CallHandleID("w")
        calls.peers[waiting] = "1213"
        center.handle(.incoming(user: "1211", waiting))
        calls.dialError = CocoaError(.fileNoSuchFile)
        await #expect(throws: (any Error).self) { try await center.call("1212", from: "1211", video: false) }
        #expect(center.ringing == waiting)
        #expect(center.active == nil)
    }
}
