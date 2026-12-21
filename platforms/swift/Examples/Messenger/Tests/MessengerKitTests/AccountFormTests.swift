import Foundation
import SwiftData
import Testing
@testable import MessengerKit

@Suite @MainActor struct AccountFormTests {
    // 1
    @Test func aNewFormIsTLSOn5061() {
        let form = AccountForm()
        #expect(form.transport == .tls)
        #expect(form.portText == "5061")
        #expect(!form.showsUDPWarning)
        #expect(form.registers)
    }

    // 1
    @Test func switchingToUDPSetsPort5060AndShowsTheWarning() {
        var form = AccountForm()
        form.setTransport(.udp)
        #expect(form.portText == "5060")
        #expect(form.showsUDPWarning)
        form.setTransport(.tls)
        #expect(form.portText == "5061")
        #expect(!form.showsUDPWarning)
    }

    // 1
    @Test func aCustomPortSurvivesASwitchOnlyWhenItWasNotTheDefault() {
        var form = AccountForm()
        form.portText = "6000"
        form.setTransport(.tcp)
        #expect(form.portText == "6000")
    }

    // 1
    @Test func anEmptyUserAnEmptyDomainOrAPortOfZeroIsRefusedWithAReason() {
        var form = AccountForm(user: "1211", domain: "127.0.0.1", password: "pw")
        #expect(form.validate() == nil)
        form.user = "  "
        #expect(form.validate() == .emptyUser)
        form.user = "1211"
        form.domain = ""
        #expect(form.validate() == .emptyDomain)
        form.domain = "127.0.0.1"
        form.portText = "0"
        #expect(form.validate() == .badPort)
        form.portText = "abc"
        #expect(form.validate() == .badPort)
        form.portText = "70000"
        #expect(form.validate() == .badPort)
        form.portText = "5061"
        form.password = ""
        #expect(form.validate() == .emptyPassword)
    }

    // 1
    @Test func editingASavedProfileFillsTheFormAndKeepsItsPort() {
        let profile = AccountProfile(user: "1212", domain: "pbx.example", port: 7000, transportRaw: "tcp",
                                     caFileName: "ca.pem", registers: false, profileName: "Anna")
        let form = AccountForm(profile: profile, password: "secret")
        #expect(form.user == "1212")
        #expect(form.domain == "pbx.example")
        #expect(form.portText == "7000")
        #expect(form.transport == .tcp)
        #expect(form.caFileName == "ca.pem")
        #expect(!form.registers)
        #expect(form.profileName == "Anna")
        #expect(form.password == "secret")
        var other = AccountProfile(user: "x", domain: "y", port: 1, transportRaw: "tls")
        form.apply(to: other)
        #expect(other.port == 7000)
        #expect(other.transportRaw == "tcp")
        #expect(other.profileName == "Anna")
        other = form.makeProfile()
        #expect(other.user == "1212" && other.port == 7000)
    }

    // 2
    @Test func appearanceMapsToTheColorSchemeOverride() {
        #expect(Appearance.system.colorScheme == nil)
        #expect(Appearance.light.colorScheme == .light)
        #expect(Appearance.dark.colorScheme == .dark)
    }

    // 2
    @Test func appearanceSurvivesARestart() throws {
        let suite = "AccountFormTests-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        #expect(AppearanceStore(defaults: defaults).appearance == .system)
        AppearanceStore(defaults: defaults).appearance = .dark
        #expect(AppearanceStore(defaults: defaults).appearance == .dark)
        defaults.set("garbage", forKey: AppearanceStore.key)
        #expect(AppearanceStore(defaults: defaults).appearance == .system)
    }

    @Test func aUserOfAnotherStoredAccountIsADuplicateOnAnyDomain() {
        let form = AccountForm(user: " 1211 ", domain: "pbx.example", password: "pw")
        #expect(form.validate(otherUsers: ["1212"]) == nil)
        #expect(form.validate(otherUsers: ["1211"]) == .duplicateUser)
        #expect(form.validate() == nil)
    }

    // 2
    @Test func theProfileNameIsStoredInTheProfileAndSurvivesASave() async throws {
        let container = try ModelContainer(
            for: AccountProfile.self, Chat.self, ChatMessage.self, CallRecord.self,
            configurations: ModelConfiguration(isStoredInMemoryOnly: true))
        let context = ModelContext(container)
        var form = AccountForm(user: "1211", domain: "127.0.0.1", password: "pw")
        form.profileName = "Yuriy"
        context.insert(form.makeProfile())
        try context.save()
        let stored = try context.fetch(FetchDescriptor<AccountProfile>())
        #expect(stored.first?.profileName == "Yuriy")
    }

    // 1
    @Test func theCAImporterCopiesTheFileIntoTheDataDirectoryUnderAResolvableName() throws {
        let fm = FileManager.default
        let base = fm.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let data = base.appendingPathComponent("data")
        try fm.createDirectory(at: data, withIntermediateDirectories: true)
        let source = base.appendingPathComponent("my ca.pem")
        try Data("PEM".utf8).write(to: source)
        let name = try CAImport.copy(source, to: data)
        #expect(name == "my ca.pem")
        #expect(try Data(contentsOf: data.appendingPathComponent(name)) == Data("PEM".utf8))
        // a second file of the same name does not overwrite the first
        let other = base.appendingPathComponent("other/my ca.pem")
        try fm.createDirectory(at: other.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("OTHER".utf8).write(to: other)
        let second = try CAImport.copy(other, to: data)
        #expect(second != name)
        #expect(try Data(contentsOf: data.appendingPathComponent(name)) == Data("PEM".utf8))
        #expect(try Data(contentsOf: data.appendingPathComponent(second)) == Data("OTHER".utf8))
    }
}
