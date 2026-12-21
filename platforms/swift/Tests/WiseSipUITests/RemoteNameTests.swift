#if os(macOS)
import SwiftUI
import Testing

@testable import WiseSip
@testable import WiseSipUI

@MainActor
struct RemoteNameTests {
    @Test(arguments: [
        ("sip:1213@172.18.0.2", "1213"),
        ("SIPS:1213@pbx.example.com:5071;transport=tls", "1213"),
        ("1213@pbx.example.com", "1213"),
        ("1213", "1213"),
        ("\"Front <desk>\" <sip:1213@pbx.example.com>;tag=a1", "1213"),
        ("sip:1213;phone-context=example.com@pbx.example.com", "1213"),
        ("tel:+380501234567;ext=12", "+380501234567"),
        ("sip:%2B380501234567@pbx.example.com", "+380501234567"),
        ("sip:john%20doe@pbx.example.com", "john doe"),
    ])
    func theUserPartIsShown(remote: String, shown: String) {
        #expect(RemoteName.text(name: nil, remote: remote) == shown)
    }

    @Test func aPasswordInTheUriIsNeverShown() {
        #expect(RemoteName.text(name: nil, remote: "sip:bob:hush@pbx.example.com") == "bob")
    }

    @Test(arguments: [
        ("sip:pbx.example.com", "pbx.example.com"),
        ("sip:pbx.example.com:5070;lr", "pbx.example.com"),
        ("sip:@pbx.example.com", "pbx.example.com"),
        ("sip:[2001:db8::1]:5070", "[2001:db8::1]"),
    ])
    func aUriWithoutAUserShowsItsHost(remote: String, shown: String) {
        #expect(RemoteName.text(name: nil, remote: remote) == shown)
    }

    /// The far end chooses these characters: a line break or a text-direction override could dress the caller up as another.
    @Test(arguments: ["12%0A13", "12%E2%80%AE13", "12%zz13", "%FF"])
    func anEscapeThatIsNoPrintableTextStaysAsItCame(user: String) {
        #expect(RemoteName.text(name: nil, remote: "sip:\(user)@pbx.example.com") == user)
    }

    @Test(arguments: ["sip:12\u{202E}13@pbx.example.com", "sip:12\n13@pbx.example.com", "12\u{200B}13", "sip:@\u{202E}1213"])
    func anUnprintableCharacterThatCameBareIsLeftOut(remote: String) {
        #expect(RemoteName.text(name: nil, remote: remote) == "1213")
    }

    @Test(arguments: ["\"9999\" <sip:1213@pbx.example.com>;tag=<9999>", "\"a \\\" <sip:9999@x>\" <sip:1213@pbx.example.com>"])
    func angleBracketsOutsideTheAddressDoNotPassForIt(remote: String) {
        #expect(RemoteName.text(name: nil, remote: remote) == "1213")
    }

    /// Neither may a combining mark that joins the closing quote hide it.
    @Test(arguments: [" \"a <sip:9999@x>\" <sip:1213@h>", "\"a <sip:9999@x>\"\u{0301} <sip:1213@h>"])
    func aQuotedNameIsSkippedHoweverItIsWritten(remote: String) {
        #expect(RemoteName.text(name: nil, remote: remote) == "1213")
    }

    @Test(arguments: [
        ("sip:%20%20@pbx.example.com", "%20%20"),
        ("sip:%E2%A0%80@pbx.example.com", "%E2%A0%80"),
        ("sip:\u{00A0}@pbx.example.com", "pbx.example.com"),
        ("sip:\u{2800}@pbx.example.com", "pbx.example.com"),
        ("sip:\u{3164}@pbx.example.com", "pbx.example.com"),
        ("\u{202E}", "%E2%80%AE"),
        ("  ", "%20%20"),
    ])
    func anAddressThatCannotBeSeenNeverLeavesTheTitleBlank(remote: String, shown: String) {
        #expect(RemoteName.text(name: nil, remote: remote) == shown)
    }

    @Test(arguments: ["", "sip:", "<>"])
    func aUriOfNothingIsShownAsItCame(remote: String) {
        #expect(RemoteName.text(name: nil, remote: remote) == remote)
    }

    @Test func aNameWinsOverTheUriAndABlankOneDoesNot() {
        #expect(RemoteName.text(name: " Sam ", remote: "sip:1213@172.18.0.2") == "Sam")
        #expect(RemoteName.text(name: "  ", remote: "sip:1213@172.18.0.2") == "1213")
    }

    @Test func bothCallScreensShowTheNameOrTheUserPart() {
        let call = Call.preview(state: .incoming, remote: "sip:1213@172.18.0.2", direction: .incoming)
        #expect(CallView(call).title == "1213")
        #expect(CallView(call, name: "Sam").title == "Sam")
        #expect(IncomingCallView(call).title == "1213")
        #expect(IncomingCallView(call, name: "Sam").title == "Sam")
    }

    @Test func thePictureOfACallFollowsTheName() throws {
        func picture(_ view: some SwiftUI.View, _ name: String) throws -> Data { try RenderTests.render(view, name: name).data }
        let uri = Call.preview(state: .calling, remote: "sip:1213@172.18.0.2", hasVideo: false)
        let user = Call.preview(state: .calling, remote: "1213", hasVideo: false)
        #expect(try picture(CallView(uri), "swift-callview-uri.png") == picture(CallView(user), "swift-callview-user.png"))
        #expect(try picture(CallView(uri, name: "Sam"), "swift-callview-name.png") != picture(CallView(user), "swift-callview-user.png"))
        #expect(try picture(IncomingCallView(uri), "swift-incoming-uri.png") == picture(IncomingCallView(user), "swift-incoming-user.png"))
        #expect(try picture(IncomingCallView(uri, name: "Sam"), "swift-incoming-name.png") != picture(IncomingCallView(user), "swift-incoming-user.png"))
    }
}
#endif
