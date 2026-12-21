import AppKit
import SwiftUI
import WiseSipDemoKit

@MainActor let sharedModel = PhoneModel(options: LaunchOptions.parse(Array(CommandLine.arguments.dropFirst())))

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    private var termSource: DispatchSourceSignal?

    func applicationDidFinishLaunching(_ notification: Notification) {
        signal(SIGTERM, SIG_IGN)
        let source = DispatchSource.makeSignalSource(signal: SIGTERM, queue: .main)
        // `terminate` waits for the phone in a nested run loop. Called straight from this handler
        // it would wait inside the main queue, which then runs nothing else, the shutdown task
        // included; handed to the run loop, it leaves the main queue free.
        source.setEventHandler {
            RunLoop.main.perform { MainActor.assumeIsolated { NSApp.terminate(nil) } }
        }
        source.resume()
        termSource = source
        if let icon = BrandMark.dockIcon() { NSApp.applicationIconImage = icon }
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        Task {
            await sharedModel.shutdown(timeout: 3)
            NSApp.reply(toApplicationShouldTerminate: true)
        }
        return .terminateLater
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
}

@main
struct WiseSipDemoApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate
    @AppStorage("themeMode") private var themeModeRaw: String = ThemeMode.system.rawValue
    @State private var localizer = Localizer()

    private var themeMode: ThemeMode {
        ThemeMode(rawValue: themeModeRaw) ?? .system
    }

    private var themeModeBinding: Binding<ThemeMode> {
        Binding(
            get: { themeMode },
            set: { themeModeRaw = $0.rawValue }
        )
    }

    var body: some Scene {
        Window(localizer.string(.appWindowTitle), id: "phone") {
            ThemeEnvironmentView(mode: themeMode) {
                ContentView(model: sharedModel)
                    .environment(localizer)
                    .frame(minWidth: 1000, minHeight: 660)
                    .background(WindowPlacer(x: sharedModel.options.windowX, y: sharedModel.options.windowY))
                    .sheet(isPresented: Binding(
                        get: { sharedModel.showAccountEditor },
                        set: { sharedModel.showAccountEditor = $0 }
                    )) {
                        ThemeEnvironmentView(mode: themeMode) {
                            AccountEditorView(model: sharedModel)
                                .environment(localizer)
                        }
                    }
            }
        }
        .windowStyle(.hiddenTitleBar)
        .defaultSize(width: 1180, height: 760)
        .commands { CallCommands(model: sharedModel, localizer: localizer, themeMode: themeModeBinding) }
    }
}

/// The call's commands in the menu bar, each with a key.
struct CallCommands: Commands {
    @Bindable var model: PhoneModel
    @Bindable var localizer: Localizer
    @Binding var themeMode: ThemeMode

    private func appearanceLabel(_ mode: ThemeMode) -> String {
        switch mode {
        case .system: localizer.string(.appearanceSystem)
        case .light: localizer.string(.appearanceLight)
        case .dark: localizer.string(.appearanceDark)
        }
    }

    var body: some Commands {
        CommandGroup(replacing: .appSettings) {
            Button(localizer.string(.menuManageAccounts)) {
                model.showAccountEditor = true
            }
            .keyboardShortcut(",", modifiers: .command)
        }
        CommandMenu(localizer.string(.menuCall)) {
            Button(localizer.string(.menuVideoCall)) { model.call(video: true) }
                .keyboardShortcut("d", modifiers: .command)
                .disabled(!model.canCall)
            Button(localizer.string(.menuAudioCall)) { model.call(video: false) }
                .keyboardShortcut("d", modifiers: [.command, .shift])
                .disabled(!model.canCall)
            Divider()
            Button(localizer.string(model.isMuted ? .menuUnmute : .menuMute)) { model.isMuted.toggle() }
                .keyboardShortcut("m", modifiers: [.command, .shift])
            Button(localizer.string(model.isCameraEnabled ? .menuStopVideo : .menuStartVideo)) {
                model.isCameraEnabled.toggle()
            }
            .keyboardShortcut("v", modifiers: [.command, .shift])
            Button(localizer.string(model.isHeld ? .menuResume : .menuHold)) { model.toggleHold() }
                .keyboardShortcut("h", modifiers: [.command, .shift])
                .disabled(!model.isCallActive)
            Button(localizer.string(.callsActionMerge)) { model.merge() }
                .keyboardShortcut("g", modifiers: [.command, .shift])
                .disabled(!model.board.canMerge)
            Divider()
            Button(localizer.string(model.isRingingOut ? .menuCancelCall : .menuHangUp)) { model.hangUp() }
                .keyboardShortcut(".", modifiers: .command)
                .disabled(!model.isCallActive && !model.isRingingOut)
        }
        CommandGroup(after: .sidebar) {
            Button(localizer.string(model.showSidebar ? .menuHideDialer : .menuShowDialer)) {
                model.showSidebar.toggle()
            }
            .keyboardShortcut("s", modifiers: [.command, .control])
            Button(localizer.string(model.showInspector ? .menuHideInspector : .menuShowInspector)) {
                model.showInspector.toggle()
            }
            .keyboardShortcut("i", modifiers: [.command, .option])
            Divider()
            Picker(localizer.string(.menuAppearance), selection: $themeMode) {
                ForEach(ThemeMode.allCases) { mode in
                    Text(appearanceLabel(mode)).tag(mode)
                }
            }
            Picker(localizer.string(.menuLanguage), selection: $localizer.language) {
                ForEach(AppLanguage.allCases) { lang in
                    Text(lang.title(in: localizer)).tag(lang)
                }
            }
        }
    }
}

/// Moves the window to the launch arguments' position (x from the left, y from the top of the main screen).
struct WindowPlacer: NSViewRepresentable {
    let x: Double?
    let y: Double?

    final class Anchor: NSView {
        var x: Double?
        var y: Double?
        private var placed = false
        override func viewDidMoveToWindow() {
            guard !placed, let window else { return }
            placed = true
            // A script finds the window to capture by this number.
            sharedModel.noteWindow(window)
            guard let x else { return }
            // SwiftUI centres or restores the window after this call; place it once that is over.
            let y = y
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) { [weak window] in
                guard let window else { return }
                let screen = window.screen ?? NSScreen.main
                let top = (screen?.visibleFrame.maxY ?? 800) - (y ?? 40)
                window.setFrameTopLeftPoint(NSPoint(x: x, y: top))
            }
        }
    }

    func makeNSView(context: Context) -> Anchor {
        let a = Anchor()
        a.x = x
        a.y = y
        return a
    }

    func updateNSView(_ nsView: Anchor, context: Context) {}
}
