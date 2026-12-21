import MessengerKit
import SwiftData
import SwiftUI

@main
struct MessengerApp: App {
    /// The app's model, or why it could not be made (the data directory or the Core).
    private let model: Result<AppModel, Error>
    /// Present in a Debug build given launch options (the live gate's); nil in a Release build and for a plain launch.
    private let runner: AutomationRunner?
    /// The screen on show; the automation's `open` and `screen` steps set it.
    private let route = ScreenRoute()
    @AppStorage(AppearanceStore.key) private var appearanceRaw = Appearance.system.rawValue

    init() {
        let made = Result { try Self.makeModel() }
        model = made
        if case let .success(model) = made, let launch = Self.launch {
            let runner = AutomationRunner(model: model, options: launch, route: route)
            self.runner = runner
            // Not tied to a window: an automated run starts at once, also when no window is shown yet.
            Task { @MainActor in await runner.run() }
        } else {
            runner = nil
        }
    }

    var body: some Scene {
        WindowGroup {
            switch model {
            case let .success(model):
                RootView()
                    .callPresenter()
                    .preferredColorScheme((Appearance(rawValue: appearanceRaw) ?? .system).colorScheme)
                    .environment(model)
                    .environment(route)
                    .environment(model.chat)
                    .environment(model.accounts)
                    .modelContainer(model.container)
                    .task { if runner == nil { await model.accounts.restoreAtLaunch() } }
            case let .failure(error):
                Text(verbatim: String(describing: error)).padding()
            }
        }
        #if os(macOS)
        // The call window: opened by `callPresenter` while a call rings or is on the screen.
        Window(String(localized: "calls.window", table: "Calls"), id: callWindowID) {
            if case let .success(model) = model {
                CallScreen()
                    .preferredColorScheme((Appearance(rawValue: appearanceRaw) ?? .system).colorScheme)
                    .closedUnlessACallIsShown()
                    .environment(model)
                    .frame(minWidth: 360, minHeight: 520)
                    // Closing the window ends the call on it (declines a ringing one) and takes an ended one away. When the
                    // app closed it nothing is shown any more, so this does nothing.
                    .onDisappear { model.callCenter.closeShown() }
            }
        }
        .defaultSize(width: 420, height: 640)
        #endif
    }

    private static let keychainService = "com.wisesip.messenger"

    /// The launch options of a Debug build (nil in Release, and when none were given). Appearance and language apply to
    /// this run only, through the argument domain of the defaults.
    private static let launch: LaunchOptions? = {
        let options: LaunchOptions?
        do { options = try LaunchOptions.parse(Array(CommandLine.arguments.dropFirst())) } catch {
            // Debug builds only (a Release build never throws): refuse the whole run, naming no value.
            FileHandle.standardOutput.write(Data("MESSENGER error launch-options \(error)\n".utf8))
            exit(2)
        }
        guard let options, !options.isEmpty else { return nil }
        var overrides = UserDefaults.standard.volatileDomain(forName: UserDefaults.argumentDomain)
        if let appearance = options.appearance { overrides[AppearanceStore.key] = appearance.rawValue }
        if let lang = options.lang { overrides["AppleLanguages"] = [lang] }
        UserDefaults.standard.setVolatileDomain(overrides, forName: UserDefaults.argumentDomain)
        return options
    }()

    @MainActor private static func makeModel() throws -> AppModel {
        let directory: URL
        if let path = launch?.dataDir {
            directory = URL(fileURLWithPath: path, isDirectory: true)
        } else {
            let support = try FileManager.default.url(
                for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true)
            directory = support.appendingPathComponent("WiseSipMessenger", isDirectory: true)
        }
        let service = launch?.keychainService(base: keychainService) ?? keychainService
        return try AppModel(dataDirectory: directory, secrets: KeychainSecrets(service: service),
                            media: launch?.synthetic == true ? .synthetic : .automatic)
    }
}

#if os(macOS)
/// Closes the call window at once when it opened with no call to show (a first launch, or a restored window). The
/// scene's own `.defaultLaunchBehavior(.suppressed)` needs macOS 15 and a `Scene` cannot be chosen by an availability
/// check on the deployment target (macOS 14), so the window decides when it appears.
private struct ClosedUnlessACallIsShown: ViewModifier {
    @Environment(AppModel.self) private var model
    @Environment(\.dismissWindow) private var dismissWindow

    func body(content: Content) -> some View {
        content.onAppear {
            let center = model.callCenter
            if center.shown.flatMap({ model.calls.call(for: $0) }) == nil { dismissWindow(id: callWindowID) }
        }
    }
}

private extension View {
    func closedUnlessACallIsShown() -> some View { modifier(ClosedUnlessACallIsShown()) }
}
#endif
