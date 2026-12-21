import Testing
import WiseSip
@testable import WiseSipDemoKit

@Suite struct PhoneStatusTests {
    private func run(_ events: [PhoneEvent], from start: PhoneStatus = PhoneStatus()) -> PhoneStatus {
        var s = start
        for e in events { s.apply(e) }
        return s
    }

    @Test func registration() {
        #expect(run([.registered(expires: 300)]).registration == .registered(expires: 300))
        #expect(run([.registrationFailed(status: 403, reason: "denied"), .stopped]).registration == .failed("denied (403)"))
        #expect(run([.registrationFailed(status: nil, reason: "timeout")]).registration == .failed("timeout"))
        #expect(run([.registrationLost(reason: "gone"), .stopped]).registration == .failed("gone"))
        #expect(run([.registered(expires: 60), .stopped]).registration == .idle)
    }

    @Test func outgoingCallThatIsAnsweredAndHungUp() {
        var s = run([.calling(target: "1002", video: true)])
        #expect(s.call == .dialing(target: "1002"))
        s.apply(.ringing)
        #expect(s.call == .ringingOut)
        s.apply(.answered(video: true))
        #expect(s.call == .active(video: true, held: false, remoteHeld: false))
        s.apply(.held)
        #expect(s.call == .active(video: true, held: true, remoteHeld: false))
        s.apply(.resumed)
        s.apply(.remoteHold)
        #expect(s.call == .active(video: true, held: false, remoteHeld: true))
        s.apply(.remoteResume)
        #expect(s.call == .active(video: true, held: false, remoteHeld: false))
        s.apply(.ended(reason: .localHangUp, report: "10 s"))
        #expect(s.call == .idle)
        #expect(s.lastEnded == "Call ended: you hung up (10 s)")
    }

    @Test func endReasons() {
        let base = run([.answered(video: false)])
        #expect(run([.ended(reason: .remoteHangUp, report: "r")], from: base).lastEnded == "Call ended: the far end hung up (r)")
        #expect(run([.ended(reason: .other, report: "r")], from: base).lastEnded == "Call ended: r")
    }

    @Test func decliningAnIncomingCallReturnsToIdle() {
        var s = run([.registered(expires: 300), .incoming(from: "sip:1001@h", video: true)])
        s.declined()
        #expect(s.call == .idle)
        #expect(s.lastEnded == "Declined the call from sip:1001@h")
        #expect(s.registration == .registered(expires: 300))
        // With no call ringing it changes nothing.
        var active = run([.incoming(from: "a", video: false), .answered(video: false)])
        let before = active
        active.declined()
        #expect(active == before)
    }

    @Test func incomingCall() {
        var s = run([.incoming(from: "sip:1001@h", video: true)])
        #expect(s.call == .incoming(from: "sip:1001@h", video: true))
        s.apply(.cancelled(from: "sip:1001@h"))
        #expect(s.call == .idle)
        #expect(s.lastEnded == "Missed call from sip:1001@h")
    }

    @Test func failedCallKeepsReason() {
        let s = run([.calling(target: "9", video: false), .failed(status: 486, reason: "busy")])
        #expect(s.call == .idle)
        #expect(s.lastEnded == "Call failed: busy (486)")
        #expect(run([.failed(status: nil, reason: "no answer")]).lastEnded == "Call failed: no answer")
    }

    @Test func newCallClearsLastEnded() {
        let s = run([.failed(status: nil, reason: "x"), .calling(target: "1", video: false)])
        #expect(s.lastEnded == nil)
    }

    @Test func eventsOutOfStateAreIgnored() {
        #expect(run([.held, .remoteHold, .ringing, .resumed]).call == .idle)
        #expect(run([.holdFailed(status: 488)]).call == .idle)
    }

    @Test func logLines() {
        #expect(PhoneEvent.registered(expires: 300).logLine == "registered, expires in 300 s")
        #expect(PhoneEvent.incoming(from: "sip:a@b", video: true).logLine == "incoming call from sip:a@b (video)")
        #expect(PhoneEvent.stopped.logLine == "stopped")
    }
}
