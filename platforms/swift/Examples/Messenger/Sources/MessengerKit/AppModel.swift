import Foundation
import Observation
import SwiftData
import WiseSip

/// The composition of the app: the container, the live accounts, the services, and the one loop over `Accounts.events`.
@MainActor @Observable public final class AppModel {
    /// Where the store, the E2E state files and the profiles' CA files are.
    public let dataDirectory: URL
    public let backend: LiveAccounts
    public let container: ModelContainer
    public let context: ModelContext
    public let chat: ChatService
    public let accounts: AccountService
    /// The SDK's calls, for the call screens (they need the SDK `Call` of a `CallHandleID`).
    public let calls: LiveCalls
    public let callCenter: CallCenter
    @ObservationIgnored private var loop: Task<Void, Never>?
    /// Told of each event after the three services handled it (the automation of a Debug run prints its lines from it).
    @ObservationIgnored public var eventObserver: (@MainActor (AppEvent) -> Void)?
    /// Told when a screen the automation waits for appears (`incoming-call`), by that screen.
    @ObservationIgnored public var screenObserver: (@MainActor (String) -> Void)?

    public init(dataDirectory: URL, secrets: SecretStore, media: MediaOptions) throws {
        try FileManager.default.createDirectory(at: dataDirectory, withIntermediateDirectories: true)
        self.dataDirectory = dataDirectory
        let configuration = ModelConfiguration(url: dataDirectory.appendingPathComponent("Messenger.store"))
        container = try ModelContainer(
            for: AccountProfile.self, Chat.self, ChatMessage.self, CallRecord.self, configurations: configuration)
        // The views read the container's main context (`.modelContainer`): the services write through the same one, or a
        // text stored by the chat service never reaches a screen that is already showing the chat.
        context = container.mainContext
        backend = try LiveAccounts(media: media)
        chat = ChatService(backend: backend, context: context)
        accounts = AccountService(accounts: backend, secrets: secrets, stateFile: StateFile(directory: dataDirectory),
                                  context: context, caDirectory: dataDirectory,
                                  accountRemoved: { [chat] user in chat.forget(user: user) })
        calls = LiveCalls(backend)
        callCenter = CallCenter(calls: calls, context: context, clock: { Date() })
        // The one reader of the SDK's events: the chat service, then the account service, then the call centre.
        let chat = chat, accounts = accounts, callCenter = callCenter, backend = backend
        loop = Task { @MainActor [weak self] in
            await backend.run { event in
                chat.handle(event)
                accounts.handle(event)
                callCenter.handle(event)
                self?.eventObserver?(event)
            }
        }
    }

    /// Stops every account and the Bridge, and waits for the loop to end. Await it before the app exits.
    public func stop() async {
        await backend.stop()
        await loop?.value
    }
}
