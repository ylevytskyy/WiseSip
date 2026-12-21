import Testing
@testable import WiseSipDemoKit

@Suite struct PeerTests {
    @Test func aBareNumberIsItsOwnName() {
        let p = Peer("1003")
        #expect(p.name == "1003")
        #expect(p.address == "1003")
        #expect(p.initials == "")
    }

    @Test func aSipUriGivesUserAndHostWithoutPortOrParameters() {
        let p = Peer("sip:1001@192.168.1.10:5070;transport=udp")
        #expect(p.name == "1001")
        #expect(p.address == "1001@192.168.1.10")
    }

    @Test func aDisplayNameWinsOverTheUser() {
        let p = Peer("\"Alice Cooper\" <sip:alice@example.org>;tag=abc")
        #expect(p.name == "Alice Cooper")
        #expect(p.address == "alice@example.org")
        #expect(p.initials == "AC")
    }

    @Test func anUnquotedDisplayNameAndAngleBrackets() {
        let p = Peer("Bob <sips:bob@example.org?subject=x>")
        #expect(p.name == "Bob")
        #expect(p.address == "bob@example.org")
        #expect(p.initials == "B")
    }

    @Test func aUriWithoutUserIsNamedByItsHost() {
        let p = Peer("<sip:pbx.example.org>")
        #expect(p.name == "pbx.example.org")
        #expect(p.address == "pbx.example.org")
    }

    @Test func anIPv6HostKeepsItsBracketsAndLosesItsPort() {
        #expect(Peer("sip:a@[2001:db8::1]:5060").address == "a@[2001:db8::1]")
        #expect(Peer("sip:a@[2001:db8::1]").address == "a@[2001:db8::1]")
    }

    @Test func theHueIsStableAndInRange() {
        let a = Peer("sip:1001@host"), b = Peer("sip:1001@host"), c = Peer("sip:1003@host")
        #expect(a.hue == b.hue)
        #expect(a.hue != c.hue)
        #expect(a.hue >= 0 && a.hue < 1)
        #expect(Peer("1003").hue == c.hue)
        // Neighbouring numbers must not look alike.
        #expect(abs(Peer("1001").hue - Peer("1003").hue) > 0.05)
        #expect(abs(Peer("1001").hue - Peer("1002").hue) > 0.05)
    }

    @Test func emptyTextDoesNotCrash() {
        #expect(Peer("  ").name == "Unknown")
    }
}

@Suite struct CallClockTests {
    @Test func minutesAndHours() {
        #expect(CallClock.format(0) == "0:00")
        #expect(CallClock.format(3.9) == "0:03")
        #expect(CallClock.format(65) == "1:05")
        #expect(CallClock.format(3723) == "1:02:03")
        #expect(CallClock.format(-4) == "0:00")
    }
}
