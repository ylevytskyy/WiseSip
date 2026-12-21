#if os(macOS)  // the throwaway CA runs openssl by Process, which iOS lacks; the live stage covers iOS
import Foundation
import SwiftData
import Testing
import WiseSip
@testable import MessengerKit

private let liveEnvironment = ProcessInfo.processInfo.environment
private let liveNote: Comment = "set WISESIP_PBX_TLS=1 (PBX up; the CA is WISESIP_CA_FILE, else the root checkout's docker/asterisk/tls/ca.pem)"

/// The PBX's CA: WISESIP_CA_FILE, else docker/asterisk/tls/ca.pem of this checkout, else of the main checkout (a worktree
/// of `<root>-wt/<slice>` has none of its own).
private func pbxCA(file: String = #filePath) -> String? {
    if let path = liveEnvironment["WISESIP_CA_FILE"] { return path }
    var candidates: [String] = []
    var url = URL(fileURLWithPath: file)
    while url.path != "/" {
        url.deleteLastPathComponent()
        candidates.append(url.appendingPathComponent("docker/asterisk/tls/ca.pem").path)
        if url.lastPathComponent.hasSuffix("-wt") {
            candidates.append(url.deletingLastPathComponent().appendingPathComponent(String(url.lastPathComponent.dropLast(3)))
                .appendingPathComponent("docker/asterisk/tls/ca.pem").path)
        }
    }
    return candidates.first { FileManager.default.fileExists(atPath: $0) }
}

/// A CA that did not sign the PBX's certificate; returns its PEM path.
private func throwawayCA(in directory: URL) throws -> String {
    let key = directory.appendingPathComponent("key.pem").path
    let pem = directory.appendingPathComponent("throwaway.pem").path
    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/usr/bin/openssl")
    process.arguments = ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", key, "-out", pem, "-days", "1",
                         "-subj", "/CN=wisesip-throwaway-ca"]
    process.standardOutput = FileHandle.nullDevice
    process.standardError = FileHandle.nullDevice
    try process.run()
    process.waitUntilExit()
    #expect(process.terminationStatus == 0)
    return pem
}

/// One app of the test: an `AppModel` of its own data directory, as the account `user` over TLS.
@MainActor private final class LiveApp {
    let user: String
    let directory: URL
    let model: AppModel

    init(user: String) throws {
        self.user = user
        directory = FileManager.default.temporaryDirectory.appendingPathComponent("messenger-live-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        model = try AppModel(dataDirectory: directory, secrets: MemorySecrets(), media: .synthetic)
    }

    /// Copies the CA into the data directory (as the app does) and saves the profile.
    func signIn(caFile: String) async throws {
        let name = "ca-\(user).pem"
        try FileManager.default.copyItem(atPath: caFile, toPath: directory.appendingPathComponent(name).path)
        let profile = AccountService.newProfile(user: user, domain: "127.0.0.1")
        profile.port = 5071
        profile.caFileName = name
        try await model.accounts.save(profile, password: "test\(user)")
    }

    func message(withText text: String, peer: String) -> ChatMessage? {
        let chats = (try? model.context.fetch(FetchDescriptor<Chat>())) ?? []
        return chats.first { $0.accountUser == user && $0.peer == peer }?.messages.first { $0.text == text }
    }

    func stop() async {
        await model.stop()
        try? FileManager.default.removeItem(at: directory)
    }
}

@MainActor private func eventually(seconds: Double = 30, _ condition: @MainActor () -> Bool) async -> Bool {
    let deadline = Date().addingTimeInterval(seconds)
    while Date() < deadline {
        if condition() { return true }
        try? await Task.sleep(for: .milliseconds(100))
    }
    return condition()
}

@Suite(.serialized) @MainActor struct LiveTextTests {
    // 3
    @Test(.enabled(if: liveEnvironment["WISESIP_PBX_TLS"] == "1", liveNote))
    func twoAppsExchangeEncryptedTextsAndTheTextLimitIs548Bytes() async throws {
        let ca = try #require(pbxCA(), "the PBX's CA was not found")
        let a = try LiveApp(user: "1211")
        let b = try LiveApp(user: "1212")
        try await a.signIn(caFile: ca)
        try await b.signIn(caFile: ca)
        let registered = await eventually {
            a.model.accounts.status(of: "1211") == .registered && b.model.accounts.status(of: "1212") == .registered
        }
        #expect(registered, "registration: \(a.model.accounts.status(of: "1211")), \(b.model.accounts.status(of: "1212"))")

        let hello = "Привіт 👋"
        await a.model.chat.send(hello, to: "1212", from: "1211")
        let helloArrived = await eventually { b.message(withText: hello, peer: "1211") != nil }
        #expect(helloArrived)
        #expect(b.message(withText: hello, peer: "1211")?.encrypted == true)
        let helloDelivered = await eventually { a.message(withText: hello, peer: "1212")?.state == .delivered }
        #expect(helloDelivered)
        #expect(a.message(withText: hello, peer: "1212")?.encrypted == true)

        let reply = "Вітаю 🙂"
        await b.model.chat.send(reply, to: "1211", from: "1212")
        let replyArrived = await eventually { a.message(withText: reply, peer: "1212") != nil }
        #expect(replyArrived)
        #expect(a.message(withText: reply, peer: "1212")?.encrypted == true)
        let replyDelivered = await eventually { b.message(withText: reply, peer: "1211")?.state == .delivered }
        #expect(replyDelivered)

        let limit = String(repeating: "a", count: textLimitBytes)
        await a.model.chat.send(limit, to: "1212", from: "1211")
        let limitDelivered = await eventually { a.message(withText: limit, peer: "1212")?.state == .delivered }
        #expect(limitDelivered, "548 bytes: \(String(describing: a.message(withText: limit, peer: "1212")?.stateRaw)) \(String(describing: a.message(withText: limit, peer: "1212")?.failureReason))")

        let over = String(repeating: "a", count: textLimitBytes + 1)
        await a.model.chat.send(over, to: "1212", from: "1211")
        let refused = try #require(a.message(withText: over, peer: "1212"))
        #expect(refused.state == .failed)
        #expect(refused.failureReason == SendRefusal.tooLong.rawValue)
        // Around the app's check the SDK refuses the same text.
        var sdkError: SendError?
        do { _ = try await a.model.backend.sendText(from: "1211", to: "1212", text: over) } catch { sdkError = error }
        #expect(sdkError == .invalidArgument)

        await a.stop()
        await b.stop()
    }

    // 4
    @Test(.enabled(if: liveEnvironment["WISESIP_PBX_TLS"] == "1", liveNote))
    func aCAThatDidNotSignTheServerFailsTheRegistration() async throws {
        let app = try LiveApp(user: "1213")
        let wrong = try throwawayCA(in: app.directory)
        try await app.signIn(caFile: wrong)
        let failed = await eventually {
            if case .failed = app.model.accounts.status(of: "1213") { return true }
            return false
        }
        #expect(failed, "status is \(app.model.accounts.status(of: "1213"))")
        await app.stop()
    }
}
#endif
