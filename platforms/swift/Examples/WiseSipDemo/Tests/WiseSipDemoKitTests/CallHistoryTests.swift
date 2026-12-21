import Foundation
import Testing
import WiseSip
@testable import WiseSipDemoKit

@Suite struct CallHistoryTests {
    private let t0 = Date(timeIntervalSince1970: 1_000_000)

    @Test func anAnsweredOutgoingCallIsRecordedWithItsDuration() {
        var h = CallHistory()
        h.apply(.calling(target: "1003", video: true), at: t0)
        #expect(h.current?.peer == "1003")
        #expect(h.current?.answeredAt == nil)
        h.apply(.ringing, at: t0 + 1)
        h.apply(.answered(video: true), at: t0 + 2)
        #expect(h.current?.answeredAt == t0 + 2)
        h.apply(.ended(reason: .remoteHangUp, report: "r"), at: t0 + 12)
        #expect(h.current == nil)
        #expect(h.records.count == 1)
        let r = h.records[0]
        #expect(r.peer == "1003")
        #expect(r.direction == .outgoing)
        #expect(r.video)
        #expect(r.startedAt == t0)
        #expect(r.outcome == .answered(duration: 10))
    }

    @Test func theAnswerDecidesWhetherTheCallHasVideo() {
        var h = CallHistory()
        h.apply(.incoming(from: "sip:1001@h", video: true), at: t0)
        h.apply(.answered(video: false), at: t0 + 1)
        h.apply(.ended(reason: .localHangUp, report: ""), at: t0 + 2)
        #expect(h.records[0].video == false)
        #expect(h.records[0].direction == .incoming)
    }

    @Test func aCallerThatGivesUpIsAMissedCall() {
        var h = CallHistory()
        h.apply(.incoming(from: "sip:1001@h", video: false), at: t0)
        h.apply(.cancelled(from: "sip:1001@h"), at: t0 + 3)
        #expect(h.records[0].outcome == .missed)
        #expect(h.missedCount == 1)
    }

    @Test func decliningIsRecorded() {
        var h = CallHistory()
        h.apply(.incoming(from: "sip:1001@h", video: true), at: t0)
        h.declined()
        #expect(h.current == nil)
        #expect(h.records[0].outcome == .declined)
    }

    @Test func anOutgoingCallThatFailsKeepsItsReason() {
        var h = CallHistory()
        h.apply(.calling(target: "1009", video: false), at: t0)
        h.apply(.failed(status: 404, reason: "Not Found"), at: t0 + 1)
        #expect(h.records[0].outcome == .failed("Not Found (404)"))
    }

    @Test func anOutgoingCallWeGaveUpIsCancelledNotFailed() {
        var h = CallHistory()
        h.apply(.calling(target: "1003", video: true), at: t0)
        h.hangUpRequested()
        h.apply(.failed(status: nil, reason: "cancelled"), at: t0 + 1)
        #expect(h.records[0].outcome == .cancelled)
    }

    @Test func aHangUpOfAnAnsweredCallIsNotACancel() {
        var h = CallHistory()
        h.apply(.calling(target: "1003", video: true), at: t0)
        h.apply(.answered(video: true), at: t0 + 1)
        h.hangUpRequested()
        h.apply(.ended(reason: .localHangUp, report: ""), at: t0 + 5)
        #expect(h.records[0].outcome == .answered(duration: 4))
    }

    @Test func stoppingThePhoneClosesTheCall() {
        var h = CallHistory()
        h.apply(.calling(target: "1003", video: true), at: t0)
        h.apply(.answered(video: true), at: t0 + 1)
        h.apply(.stopped, at: t0 + 4)
        #expect(h.current == nil)
        #expect(h.records[0].outcome == .answered(duration: 3))
    }

    @Test func theNewestRecordIsFirstAndIdsAreUnique() {
        var h = CallHistory()
        for i in 0..<3 {
            h.apply(.calling(target: "10\(i)", video: false), at: t0)
            h.apply(.failed(status: 486, reason: "Busy Here"), at: t0)
        }
        #expect(h.records.map(\.peer) == ["102", "101", "100"])
        #expect(Set(h.records.map(\.id)).count == 3)
    }

    @Test func eventsHaveALogKind() {
        #expect(PhoneEvent.registered(expires: 60).logKind == .registration)
        #expect(PhoneEvent.registrationFailed(status: 403, reason: "x").logKind == .error)
        #expect(PhoneEvent.answered(video: true).logKind == .call)
        #expect(PhoneEvent.held.logKind == .hold)
        #expect(PhoneEvent.holdFailed(status: 491).logKind == .error)
        #expect(PhoneEvent.cancelled(from: "x").logKind == .warning)
    }

    @Test func recordsOfSeveralAccountsMergeWithUniqueIdsNewestFirst() {
        var a = CallHistory(), b = CallHistory()
        a.apply(.calling(target: "1173", video: false), at: t0)
        a.apply(.answered(video: false), at: t0 + 1)
        a.apply(.ended(reason: .remoteHangUp, report: ""), at: t0 + 5)
        b.apply(.incoming(from: "sip:1174@h", video: false), at: t0 + 2)
        b.apply(.cancelled(from: "sip:1174@h"), at: t0 + 3)
        #expect(a.records[0].id == b.records[0].id)

        var all = CallHistory()
        all.merge(b.records)
        all.merge(a.records)
        #expect(all.records.map(\.peer) == ["1173", "sip:1174@h"])
        #expect(Set(all.records.map(\.id)).count == 2)
        #expect(all.records[0].outcome == .answered(duration: 4))
        #expect(all.records[1].outcome == .missed)
        #expect(all.missedCount == 1)

        // A later merge keeps the ids given before.
        let before = all.records.map(\.id)
        all.merge(a.records)
        #expect(all.records.count == 3)
        #expect(Array(all.records.dropFirst().map(\.id)) == before)
        #expect(Set(all.records.map(\.id)).count == 3)
    }
}
