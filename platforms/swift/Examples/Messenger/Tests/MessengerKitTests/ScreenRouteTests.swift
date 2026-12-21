import Testing
@testable import MessengerKit

@Suite @MainActor struct ScreenRouteTests {
    @Test func openShowsTheChatOfThePeerUnderTheUsersAccount() {
        let route = ScreenRoute()
        route.section = .calls
        #expect(route.apply(.open(peer: "1212"), user: "1211"))
        #expect(route.section == .chats)
        #expect(route.chat == ChatTarget(user: "1211", peer: "1212"))
        #expect(!route.showsContact)
    }

    @Test func theChatsScreenClosesTheConversationAndTheContact() {
        let route = ScreenRoute()
        route.apply(.open(peer: "1212"), user: "1211")
        route.apply(.screen(.contact), user: "1211")
        #expect(route.apply(.screen(.chats), user: "1211"))
        #expect(route.section == .chats)
        #expect(route.chat == nil)
        #expect(!route.showsContact)
    }

    @Test func theCallsScreenShowsTheCallLog() {
        let route = ScreenRoute()
        route.apply(.open(peer: "1212"), user: "1211")
        #expect(route.apply(.screen(.calls), user: "1211"))
        #expect(route.section == .calls)
        #expect(route.chat == nil)
    }

    @Test func theContactScreenOpensTheContactOfTheOpenChat() {
        let route = ScreenRoute()
        route.apply(.open(peer: "1213"), user: "1211")
        #expect(route.apply(.screen(.contact), user: "1211"))
        #expect(route.showsContact)
        #expect(route.chat == ChatTarget(user: "1211", peer: "1213"))
        #expect(route.apply(.screen(.conversation), user: "1211"))
        #expect(!route.showsContact)
        #expect(route.chat == ChatTarget(user: "1211", peer: "1213"))
    }

    @Test func theContactScreenIsOnTheChatsSectionWhateverSectionWasUp() {
        let route = ScreenRoute()
        route.apply(.open(peer: "1212"), user: "1211")
        route.section = .settings
        #expect(route.apply(.screen(.contact), user: "1211"))
        #expect(route.section == .chats)
    }

    @Test func theCallsScreenClosesAnOpenContact() {
        let route = ScreenRoute()
        route.apply(.open(peer: "1212"), user: "1211")
        route.apply(.screen(.contact), user: "1211")
        #expect(route.showsContact)
        route.apply(.screen(.calls), user: "1211")
        #expect(!route.showsContact)
    }

    @Test func conversationAndContactNeedAnOpenedChat() {
        let route = ScreenRoute()
        #expect(!route.apply(.screen(.conversation), user: "1211"))
        #expect(!route.apply(.screen(.contact), user: "1211"))
        #expect(route.chat == nil)
        #expect(!route.showsContact)
    }

    @Test func aStepThatIsNotNavigationChangesNothing() {
        let route = ScreenRoute()
        route.apply(.open(peer: "1212"), user: "1211")
        #expect(!route.apply(.wait(1), user: "1211"))
        #expect(!route.apply(.screenshot(name: "chat-list"), user: "1211"))
        #expect(route.chat == ChatTarget(user: "1211", peer: "1212"))
    }
}
