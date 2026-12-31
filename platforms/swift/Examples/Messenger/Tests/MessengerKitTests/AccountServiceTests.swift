import Foundation
import SwiftData
import Testing
import WiseSip
@testable import MessengerKit

@Suite @MainActor struct AccountServiceTests {
    private struct Rig {
        let fake: FakeAccounts
        let secrets: MemorySecrets
        let stateFile: StateFile
        let directory: URL
        let context: ModelContext
        let service: AccountService
    }

    private func rig(caDirectory: URL? = nil, secrets: MemorySecrets = MemorySecrets(), directory sharedDirectory: URL? = nil,
                     accountRemoved: (@MainActor (String) -> Void)? = nil) throws -> Rig {
        let directory = sharedDirectory ?? FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let container = try ModelContainer(
            for: AccountProfile.self, Chat.self, ChatMessage.self, CallRecord.self,
            configurations: ModelConfiguration(isStoredInMemoryOnly: true))
        let context = ModelContext(container)
        let fake = FakeAccounts()
        let stateFile = StateFile(directory: directory)
        let service = AccountService(accounts: fake, secrets: secrets, stateFile: stateFile, context: context,
                                     caDirectory: caDirectory, accountRemoved: accountRemoved)
        return Rig(fake: fake, secrets: secrets, stateFile: stateFile, directory: directory, context: context, service: service)
    }

    private func profiles(_ context: ModelContext) throws -> [AccountProfile] { try context.fetch(FetchDescriptor<AccountProfile>()) }

    @Test func anAccountStartsWithTheEncryptionOfTheRun() async throws {
        let r = try rig()
        try await r.service.save(AccountService.newProfile(user: "1211", domain: "127.0.0.1"), password: "pw")
        r.service.mediaEncryption = .required
        r.service.keyExchange = .dtls
        try await r.service.save(AccountService.newProfile(user: "1212", domain: "127.0.0.1"), password: "pw")
        #expect(r.fake.added.map(\.account.mediaEncryption) == [.off, .required])
        #expect(r.fake.added.map(\.account.keyExchange) == [.sdes, .dtls])
    }

    @Test func anAccountStartsWithTheICEOfTheRun() async throws {
        let r = try rig()
        try await r.service.save(AccountService.newProfile(user: "1211", domain: "127.0.0.1"), password: "pw")
        let turn = Phone.ICEServer(.turnUDP, host: "192.0.2.7", user: "anna", password: "turn-word")
        r.service.ice = .relayOnly
        r.service.iceServers = [turn]
        r.service.followsNetworkChanges = true
        try await r.service.save(AccountService.newProfile(user: "1212", domain: "127.0.0.1"), password: "pw")
        #expect(r.fake.added.map(\.account.ice) == [.off, .relayOnly])
        #expect(r.fake.added.map(\.account.iceServers) == [[], [turn]])
        #expect(r.fake.added.map(\.account.followsNetworkChanges) == [false, true])
    }

    // 1
    @Test func aNewProfileDefaultsToTLSOn5061WithRegistersOnAndItsPasswordGoesToTheSecretStoreOnly() async throws {
        let r = try rig()
        _ = try r.secrets.endToEndKey(for: "1211") // the key exists, so the old state file is still the account's
        _ = r.stateFile.save(Data("old state".utf8), user: "1211")
        let profile = AccountService.newProfile(user: "1211", domain: "127.0.0.1")
        #expect(profile.transportRaw == "tls")
        #expect(profile.port == 5061)
        #expect(profile.registers)
        try await r.service.save(profile, password: "test1211")

        #expect(r.secrets.password(for: "1211") == "test1211")
        let stored = try profiles(r.context)
        #expect(stored.count == 1)
        let fields = [stored[0].user, stored[0].domain, stored[0].transportRaw, stored[0].profileName, stored[0].caFileName ?? ""]
        #expect(!fields.contains { $0.contains("test1211") })

        let added = try #require(r.fake.added.first)
        #expect(r.fake.added.count == 1)
        #expect(added.account.user == "1211")
        #expect(added.account.password == "test1211")
        #expect(added.account.transport == .tls)
        #expect(added.account.port == 5061)
        #expect(added.key == (try r.secrets.endToEndKey(for: "1211")).data)
        #expect(added.state == Data("old state".utf8))
        added.save(Data("new state".utf8))
        #expect(try r.stateFile.load(user: "1211") == Data("new state".utf8))
    }

    @Test func editingTheDomainOfASavedProfileRemovesAndAddsTheAccountAgain() async throws {
        let r = try rig()
        let profile = AccountService.newProfile(user: "1211", domain: "127.0.0.1")
        try await r.service.save(profile, password: "test1211")
        profile.domain = "pbx.example"
        try await r.service.save(profile, password: "test1211")
        #expect(r.fake.log == ["add:1211@127.0.0.1", "remove:1211", "add:1211@pbx.example"])
        #expect(try profiles(r.context).count == 1)
    }

    @Test func aStateFileWithoutItsKeyIsDroppedAndTheAccountStartsWithANewIdentityAndANotice() async throws {
        let r = try rig()
        _ = r.stateFile.save(Data("state of a lost key".utf8), user: "1211")
        let profile = AccountService.newProfile(user: "1211", domain: "127.0.0.1")
        try await r.service.save(profile, password: "test1211")

        let added = try #require(r.fake.added.first)
        #expect(added.state == nil)
        #expect(try r.stateFile.load(user: "1211") == nil)
        #expect(r.service.notice(of: "1211") == .newIdentity)
        #expect(r.service.status(of: "1211") == .registering)
    }

    @Test func aFailedStateSaveStopsTheAccountWithAnError() async throws {
        let r = try rig()
        _ = try r.secrets.endToEndKey(for: "1211")
        let profile = AccountService.newProfile(user: "1211", domain: "127.0.0.1")
        try await r.service.save(profile, password: "test1211")
        let added = try #require(r.fake.added.first)
        // A read-only directory: the write fails.
        try FileManager.default.setAttributes([.posixPermissions: 0o555], ofItemAtPath: r.directory.path)
        defer { try? FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: r.directory.path) }

        added.save(Data("state".utf8)) // the Core's hook, called from a Core thread
        for _ in 0..<200 where r.fake.removed.isEmpty { try await Task.sleep(for: .milliseconds(10)) }

        #expect(r.fake.removed == ["1211"])
        #expect(r.service.status(of: "1211") == .failed(AccountService.stateSaveFailed))
    }

    @Test func aFailedSaveDeletesTheStateSoTheNextLaunchStartsAsANewIdentityAndTheFailureTextSaysSo() async throws {
        let first = try rig()
        _ = try first.secrets.endToEndKey(for: "1211") // the key survives: only the state file is at stake
        try await first.service.save(AccountService.newProfile(user: "1211", domain: "127.0.0.1"), password: "test1211")
        let added = try #require(first.fake.added.first)
        // The write fails (a directory sits where the file goes) while the delete still works.
        let stateName = "1211".utf8.map { String(format: "%02x", $0) }.joined() + ".state"
        let stale = first.directory.appendingPathComponent(stateName)
        try FileManager.default.createDirectory(at: stale.appendingPathComponent("stale"), withIntermediateDirectories: true)

        added.save(Data("state".utf8))
        for _ in 0..<200 where first.fake.removed.isEmpty { try await Task.sleep(for: .milliseconds(10)) }
        #expect(first.fake.removed == ["1211"])
        // The user is told at the failure: the next start is a new identity.
        guard case let .failed(text) = first.service.status(of: "1211") else { Issue.record("not failed"); return }
        #expect(text.contains("new identity") && text.contains("key change"))

        // The relaunch: a new service over the same directory and secrets.
        let second = try rig(secrets: first.secrets, directory: first.directory)
        try await second.service.save(AccountService.newProfile(user: "1211", domain: "127.0.0.1"), password: "test1211")
        let restarted = try #require(second.fake.added.first)
        #expect(restarted.state == nil)
        #expect(second.service.notice(of: "1211") == nil)
        #expect(!FileManager.default.fileExists(atPath: stale.path))
    }

    @Test func aStateFileThatCannotBeReadStopsTheAccountAndIsNeitherDeletedNorOverwritten() async throws {
        let r = try rig()
        _ = try r.secrets.endToEndKey(for: "1211") // the key exists: the file is the account's
        #expect(r.stateFile.save(Data("good state".utf8), user: "1211"))
        let path = r.directory.appendingPathComponent("1211".utf8.map { String(format: "%02x", $0) }.joined() + ".state").path
        try FileManager.default.setAttributes([.posixPermissions: 0o000], ofItemAtPath: path)
        defer { try? FileManager.default.setAttributes([.posixPermissions: 0o644], ofItemAtPath: path) }
        let profile = AccountService.newProfile(user: "1211", domain: "127.0.0.1")

        await #expect(throws: AccountServiceError.stateFileUnreadable) { try await r.service.save(profile, password: "test1211") }
        #expect(r.fake.added.isEmpty)
        #expect(r.service.status(of: "1211") == .failed(AccountService.stateUnreadable))
        #expect(r.service.notice(of: "1211") == nil)
        try FileManager.default.setAttributes([.posixPermissions: 0o644], ofItemAtPath: path)
        #expect(try r.stateFile.load(user: "1211") == Data("good state".utf8))
    }

    @Test func anUnreadableStateFileWithoutItsKeyStartsAsANewIdentityOnceTheFileCanBeRead() async throws {
        let r = try rig() // no key: the Keychain item is lost
        #expect(r.stateFile.save(Data("old state".utf8), user: "1211"))
        let path = r.directory.appendingPathComponent("1211".utf8.map { String(format: "%02x", $0) }.joined() + ".state").path
        try FileManager.default.setAttributes([.posixPermissions: 0o000], ofItemAtPath: path)
        defer { try? FileManager.default.setAttributes([.posixPermissions: 0o644], ofItemAtPath: path) }
        let profile = AccountService.newProfile(user: "1211", domain: "127.0.0.1")
        await #expect(throws: AccountServiceError.stateFileUnreadable) { try await r.service.save(profile, password: "test1211") }
        try FileManager.default.setAttributes([.posixPermissions: 0o644], ofItemAtPath: path)

        try await r.service.setRegisters(true, for: profile)

        let added = try #require(r.fake.added.first)
        #expect(added.state == nil) // the new key cannot open the old state
        #expect(r.service.notice(of: "1211") == .newIdentity)
    }

    @Test func whenTheDeleteFailsTooTheAccountStaysStoppedUntilTheFileCanBeWritten() async throws {
        let r = try rig()
        _ = try r.secrets.endToEndKey(for: "1211")
        let profile = AccountService.newProfile(user: "1211", domain: "127.0.0.1")
        try await r.service.save(profile, password: "test1211")
        let added = try #require(r.fake.added.first)
        #expect(r.stateFile.save(Data("old".utf8), user: "1211"))
        try FileManager.default.setAttributes([.posixPermissions: 0o555], ofItemAtPath: r.directory.path)
        defer { try? FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: r.directory.path) }

        added.save(Data("new".utf8)) // the write fails, and so does the delete
        for _ in 0..<200 where r.fake.removed.isEmpty { try await Task.sleep(for: .milliseconds(10)) }
        #expect(r.fake.removed == ["1211"])

        await #expect(throws: AccountServiceError.stateFileLocked) { try await r.service.setRegisters(true, for: profile) }
        #expect(r.fake.added.count == 1)
        #expect(r.service.status(of: "1211") == .failed(AccountService.stateSaveFailed))

        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: r.directory.path)
        try await r.service.setRegisters(true, for: profile)
        #expect(r.fake.added.count == 2)
        #expect(r.fake.added[1].state == nil)
    }

    @Test func aLostKeysStateThatCannotBeDeletedStopsTheStartAndKeepsNoKeySoALaterLaunchTriesAgain() async throws {
        let r = try rig() // no key: the Keychain item is lost
        #expect(r.stateFile.save(Data("state of a lost key".utf8), user: "1211"))
        try FileManager.default.setAttributes([.posixPermissions: 0o555], ofItemAtPath: r.directory.path)
        defer { try? FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: r.directory.path) }

        let profile = AccountService.newProfile(user: "1211", domain: "127.0.0.1")
        await #expect(throws: AccountServiceError.stateFileLocked) { try await r.service.save(profile, password: "test1211") }
        #expect(r.fake.added.isEmpty)
        #expect(r.service.status(of: "1211") == .failed(AccountService.stateSaveFailed))

        // A relaunch while the file is still locked: refused again, never the old state under the key made before.
        let relaunch = try rig(secrets: r.secrets, directory: r.directory)
        let again = AccountService.newProfile(user: "1211", domain: "127.0.0.1")
        await #expect(throws: AccountServiceError.stateFileLocked) { try await relaunch.service.save(again, password: "test1211") }
        #expect(relaunch.fake.added.isEmpty)

        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: r.directory.path)
        try await relaunch.service.setRegisters(true, for: again)
        let added = try #require(relaunch.fake.added.first)
        #expect(added.state == nil)
        #expect(try r.stateFile.load(user: "1211") == nil)
        #expect(relaunch.service.notice(of: "1211") == .newIdentity)
    }

    @Test func anAccountThatNeverSavedAStateStartsAgainWithoutANotice() async throws {
        let first = try rig()
        try await first.service.save(AccountService.newProfile(user: "1211", domain: "127.0.0.1"), password: "test1211")
        #expect(first.fake.added.count == 1) // no encrypted message, so the Core never called save
        let second = try rig(secrets: first.secrets, directory: first.directory)
        try await second.service.save(AccountService.newProfile(user: "1211", domain: "127.0.0.1"), password: "test1211")
        #expect(second.fake.added.count == 1)
        #expect(second.fake.added[0].state == nil)
        #expect(second.service.notice(of: "1211") == nil)
    }

    @Test func anEarlyDeliveryOfARemovedAccountMarksNothingWhenTheUserIsAddedAgain() async throws {
        let chatRig = try rig() // only its ModelContext: the chat service writes there
        let backend = FakeChatBackend()
        let chat = ChatService(backend: backend, context: chatRig.context)
        let r = try rig(accountRemoved: { chat.forget(user: $0) })
        let first = AccountService.newProfile(user: "1211", domain: "127.0.0.1")
        try await r.service.save(first, password: "test1211")
        chat.handle(.delivered(user: "1211", id: 5)) // the receipt came before the send returned its id
        chat.handle(.keyChanged(user: "1211", peer: "1212", safetyNumber: "n1"))
        try await r.service.remove(first)

        let again = AccountService.newProfile(user: "1211", domain: "127.0.0.1")
        try await r.service.save(again, password: "test1211")
        #expect(chat.trust(user: "1211", peer: "1212") == .unknown)
        backend.outcomes = [.success(5)]
        await chat.send("hi", to: "1212", from: "1211")
        let message = try #require(try chatRig.context.fetch(FetchDescriptor<Chat>()).first?.messages.first)
        #expect(message.state == .sent)
    }

    @Test func aBrandNewAccountStartsWithoutANotice() async throws {
        let r = try rig()
        let profile = AccountService.newProfile(user: "1211", domain: "127.0.0.1")
        try await r.service.save(profile, password: "test1211")
        #expect(r.fake.added.count == 1)
        #expect(r.service.notice(of: "1211") == nil)
    }

    @Test func dismissingTheNoticeClearsIt() async throws {
        let r = try rig()
        _ = r.stateFile.save(Data("state of a lost key".utf8), user: "1211")
        let profile = AccountService.newProfile(user: "1211", domain: "127.0.0.1")
        try await r.service.save(profile, password: "test1211")
        #expect(r.service.notice(of: "1211") == .newIdentity)
        r.service.dismissNotice(of: "1211")
        #expect(r.service.notice(of: "1211") == nil)
    }

    // 2
    @Test func switchingRegistersOffRemovesTheAccountAndKeepsTheProfileOnAddsItWithTheNewestState() async throws {
        let r = try rig()
        let profile = AccountService.newProfile(user: "1211", domain: "127.0.0.1")
        try await r.service.save(profile, password: "test1211")
        try await r.service.setRegisters(false, for: profile)
        #expect(r.fake.removed == ["1211"])
        #expect(try profiles(r.context).count == 1)
        #expect(!profile.registers)
        _ = r.stateFile.save(Data("newest".utf8), user: "1211")
        try await r.service.setRegisters(true, for: profile)
        #expect(profile.registers)
        #expect(r.fake.added.count == 2)
        #expect(r.fake.added.last?.state == Data("newest".utf8))
    }

    @Test func switchingRegistersOffInTheEditorStopsARunningAccount() async throws {
        let r = try rig()
        let profile = AccountService.newProfile(user: "1211", domain: "127.0.0.1")
        try await r.service.save(profile, password: "test1211")
        profile.registers = false
        try await r.service.save(profile, password: "test1211")
        #expect(r.fake.log == ["add:1211@127.0.0.1", "remove:1211"])
        #expect(r.service.status(of: "1211") == .stopped)
        // Saving it again while it is stopped asks nothing of the SDK.
        try await r.service.save(profile, password: "test1211")
        #expect(r.fake.log == ["add:1211@127.0.0.1", "remove:1211"])
    }

    @Test func aSecondRestoreAtLaunchDoesNothingAndALaterSendingMessageStaysSending() async throws {
        let r = try rig()
        let profile = AccountService.newProfile(user: "1211", domain: "127.0.0.1")
        r.context.insert(profile)
        try r.secrets.setPassword("test1211", for: "1211")
        try r.context.save()
        await r.service.restoreAtLaunch()
        let chat = Chat(accountUser: "1211", peer: "1212")
        let sending = ChatMessage(outgoing: true, text: "a", state: .sending)
        chat.messages = [sending]
        r.context.insert(chat)
        try r.context.save()

        await r.service.restoreAtLaunch()
        #expect(r.fake.added.count == 1)
        #expect(sending.state == .sending)
    }

    @Test func restoreAtLaunchSkipsAnAccountThatAlreadyRuns() async throws {
        let r = try rig()
        let profile = AccountService.newProfile(user: "1211", domain: "127.0.0.1")
        try await r.service.save(profile, password: "test1211")
        #expect(r.fake.added.count == 1)
        await r.service.restoreAtLaunch()
        #expect(r.fake.added.count == 1)
    }

    @Test func aNewProfileWithAnExistingUserIsRefusedOnAnyDomainAndTheFirstKeepsItsSecrets() async throws {
        let r = try rig()
        let first = AccountService.newProfile(user: "1211", domain: "127.0.0.1")
        try await r.service.save(first, password: "test1211")
        let second = AccountService.newProfile(user: "1211", domain: "pbx.example")
        await #expect(throws: AccountServiceError.duplicateUser("1211")) { try await r.service.save(second, password: "other") }
        #expect(r.secrets.password(for: "1211") == "test1211")
        #expect(try profiles(r.context).count == 1)
        #expect(r.fake.added.count == 1)
        // The profile itself can still be edited.
        first.domain = "pbx.example"
        try await r.service.save(first, password: "test1211")
        #expect(try profiles(r.context).first?.domain == "pbx.example")
    }

    @Test func removingAProfileDeletesItsChatsMessagesCallsAndCAFileAndLeavesAnotherAccountsDataAlone() async throws {
        let caDirectory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: caDirectory, withIntermediateDirectories: true)
        let r = try rig(caDirectory: caDirectory)
        let mine = AccountService.newProfile(user: "1211", domain: "127.0.0.1")
        mine.caFileName = "mine.pem"
        let other = AccountService.newProfile(user: "1212", domain: "127.0.0.1")
        other.caFileName = "other.pem"
        try await r.service.save(mine, password: "a")
        try await r.service.save(other, password: "b")
        let mineFile = caDirectory.appendingPathComponent("mine.pem")
        let otherFile = caDirectory.appendingPathComponent("other.pem")
        try Data("pem".utf8).write(to: mineFile)
        try Data("pem".utf8).write(to: otherFile)
        let myChat = Chat(accountUser: "1211", peer: "1213")
        myChat.messages = [ChatMessage(outgoing: true, text: "x", state: .sent)]
        let otherChat = Chat(accountUser: "1212", peer: "1213")
        otherChat.messages = [ChatMessage(outgoing: true, text: "y", state: .sent)]
        r.context.insert(myChat)
        r.context.insert(otherChat)
        r.context.insert(CallRecord(accountUser: "1211", peer: "1213", direction: .incoming, video: false, start: Date(), duration: 1))
        r.context.insert(CallRecord(accountUser: "1212", peer: "1213", direction: .incoming, video: false, start: Date(), duration: 1))
        try r.context.save()

        try await r.service.remove(mine)
        #expect(try r.context.fetch(FetchDescriptor<Chat>()).map(\.accountUser) == ["1212"])
        #expect(try r.context.fetch(FetchDescriptor<ChatMessage>()).map(\.text) == ["y"])
        #expect(try r.context.fetch(FetchDescriptor<CallRecord>()).map(\.accountUser) == ["1212"])
        #expect(!FileManager.default.fileExists(atPath: mineFile.path))
        #expect(FileManager.default.fileExists(atPath: otherFile.path))
        #expect(try profiles(r.context).map(\.user) == ["1212"])
    }

    @Test func ifDeletingTheSecretsFailsTheProfileAndItsDataStayForARetry() async throws {
        struct Boom: Error {}
        final class FailingSecrets: SecretStore, @unchecked Sendable {
            let inner = MemorySecrets()
            var failRemove = true
            func password(for user: String) -> String? { inner.password(for: user) }
            func setPassword(_ p: String, for user: String) throws { try inner.setPassword(p, for: user) }
            func endToEndKey(for user: String) throws -> EndToEndKey { try inner.endToEndKey(for: user) }
            func removeEndToEndKey(for user: String) throws { try inner.removeEndToEndKey(for: user) }
            func removeAll(for user: String) throws {
                if failRemove { throw Boom() }
                try inner.removeAll(for: user)
            }
        }
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let container = try ModelContainer(
            for: AccountProfile.self, Chat.self, ChatMessage.self, CallRecord.self,
            configurations: ModelConfiguration(isStoredInMemoryOnly: true))
        let context = ModelContext(container)
        let secrets = FailingSecrets()
        let service = AccountService(accounts: FakeAccounts(), secrets: secrets, stateFile: StateFile(directory: directory),
                                     context: context)
        let profile = AccountService.newProfile(user: "1211", domain: "127.0.0.1")
        try await service.save(profile, password: "a")
        context.insert(Chat(accountUser: "1211", peer: "1213"))
        try context.save()

        await #expect(throws: Boom.self) { try await service.remove(profile) }
        #expect(try profiles(context).count == 1)
        #expect(try context.fetch(FetchDescriptor<Chat>()).count == 1)
        secrets.failRemove = false
        try await service.remove(profile)
        #expect(try profiles(context).isEmpty)
        #expect(try context.fetch(FetchDescriptor<Chat>()).isEmpty)
    }

    @Test func theAccountIsRemovedFromTheSDKBeforeTheProfileAndItsSecretsAreDeleted() async throws {
        let r = try rig()
        let profile = AccountService.newProfile(user: "1211", domain: "127.0.0.1")
        try await r.service.save(profile, password: "test1211")
        var storedWhenStopped: Int?
        var passwordWhenStopped: String?
        r.fake.duringRemove = {
            storedWhenStopped = (try? self.profiles(r.context).count)
            passwordWhenStopped = r.secrets.password(for: "1211")
        }
        try await r.service.remove(profile)
        #expect(storedWhenStopped == 1)
        #expect(passwordWhenStopped == "test1211")
        #expect(r.fake.removed == ["1211"])
    }

    @Test func aSecondRemoveOfAUserBeingRemovedDoesNothing() async throws {
        let r = try rig()
        let profile = AccountService.newProfile(user: "1211", domain: "127.0.0.1")
        try await r.service.save(profile, password: "test1211")
        var passwordAfterSecond: String?
        r.fake.suspendRemove = {
            try? await r.service.remove(profile)
            passwordAfterSecond = r.secrets.password(for: "1211")
        }
        try await r.service.remove(profile)
        #expect(r.fake.removed == ["1211"])
        #expect(passwordAfterSecond == "test1211")
        #expect(try profiles(r.context).isEmpty)
    }

    @Test func removingAProfileRemovesTheAccountFirstThenProfilePasswordKeyAndStateFile() async throws {
        let r = try rig()
        let profile = AccountService.newProfile(user: "1211", domain: "127.0.0.1")
        try await r.service.save(profile, password: "test1211")
        let key = try r.secrets.endToEndKey(for: "1211").data
        _ = r.stateFile.save(Data("state".utf8), user: "1211")
        var passwordWhenRemoved: String?
        var stateWhenRemoved: Data?
        r.fake.duringRemove = {
            passwordWhenRemoved = r.secrets.password(for: "1211")
            stateWhenRemoved = try? r.stateFile.load(user: "1211")
        }
        try await r.service.remove(profile)
        #expect(r.fake.removed == ["1211"])
        #expect(passwordWhenRemoved == "test1211")
        #expect(stateWhenRemoved == Data("state".utf8))
        #expect(try profiles(r.context).isEmpty)
        #expect(r.secrets.password(for: "1211") == nil)
        #expect(try r.stateFile.load(user: "1211") == nil)
        #expect(try r.secrets.endToEndKey(for: "1211").data != key)
    }

    @Test func restoreAtLaunchAddsEveryProfileThatRegistersAndFailsTheMessagesLeftSending() async throws {
        let r = try rig()
        let on = AccountService.newProfile(user: "1211", domain: "127.0.0.1")
        let off = AccountService.newProfile(user: "1212", domain: "127.0.0.1")
        off.registers = false
        r.context.insert(on)
        r.context.insert(off)
        try r.secrets.setPassword("test1211", for: "1211")
        try r.secrets.setPassword("test1212", for: "1212")
        let chat = Chat(accountUser: "1211", peer: "1212")
        let sending = ChatMessage(outgoing: true, text: "a", state: .sending)
        let sent = ChatMessage(outgoing: true, text: "b", state: .sent)
        chat.messages = [sending, sent]
        r.context.insert(chat)
        try r.context.save()

        await r.service.restoreAtLaunch()
        #expect(r.fake.added.map(\.account.user) == ["1211"])
        #expect(r.fake.added.first?.account.password == "test1211")
        #expect(sending.state == .failed)
        #expect(sending.failureReason == AccountService.quitBeforeOutcome)
        #expect(sent.state == .sent)
        #expect(sent.failureReason == nil)
    }

    @Test func registrationEventsSetTheStatusAndAFailedAddIsAFailedStatus() async throws {
        let r = try rig()
        #expect(r.service.status(of: "1211") == .stopped)
        r.service.handle(.registration(user: "1211", .registered))
        #expect(r.service.status(of: "1211") == .registered)
        r.service.handle(.registration(user: "1212", .failed("403")))
        #expect(r.service.status(of: "1212") == .failed("403"))
        #expect(r.service.status(of: "1211") == .registered)

        struct Boom: Error {}
        r.fake.addError = Boom()
        let profile = AccountService.newProfile(user: "1213", domain: "127.0.0.1")
        await #expect(throws: Boom.self) { try await r.service.save(profile, password: "x") }
        if case .failed = r.service.status(of: "1213") {} else { Issue.record("status is \(r.service.status(of: "1213"))") }
    }
}
