import MessengerKit
import SwiftUI
import WiseSip
import WiseSipUI

/// The SDK's own call screens for the call centre's state: `IncomingCallView` while a call rings, `CallView`
/// (which holds `CallControls`) while one is on the screen, and for a moment after its end, with a Close button.
struct CallScreen: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        content
            // The SDK's screens do not reach under the status bar and the home indicator: black behind them, not the page.
            .background(Color.black.ignoresSafeArea())
    }

    @ViewBuilder private var content: some View {
        let center = model.callCenter
        if let id = center.shown, let call = model.calls.call(for: id) {
            if id == center.ringing {
                IncomingCallView(call, name: center.contactName(of: id)).id(id)
                    .onAppear { model.screenObserver?("incoming-call") }
            } else {
                // One view through the call and its end: only its text changes.
                CallView(call, name: center.contactName(of: id)).id(id)
                    .overlay(alignment: .bottom) {
                        if id == center.ended {
                            CloseButton { center.dismissEnded() }.padding(.bottom, 28)
                                .onAppear { model.screenObserver?("ended-call") }
                                .onDisappear { model.screenObserver?("ended-call-gone") }
                        }
                    }
            }
        } else {
            Color.black
        }
    }
}

/// Takes the ended call off the screen; in the style of the SDK's own call buttons.
private struct CloseButton: View {
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            VStack(spacing: 6) {
                Image(systemName: "xmark").font(.system(size: 20, weight: .semibold)).foregroundStyle(.white)
                    .frame(width: 56, height: 56).background(Circle().fill(.white.opacity(0.2)))
                Text("calls.close", tableName: "Calls").font(.system(size: 12, weight: .medium)).foregroundStyle(.white)
            }
        }
        .buttonStyle(.plain)
        .keyboardShortcut(.cancelAction)
        .accessibilityLabel(Text("calls.close", tableName: "Calls"))
    }
}

extension View {
    /// Shows the call screens over this view: full screen on iPhone, a sheet on iPad, the call window on macOS.
    func callPresenter() -> some View { modifier(CallPresenter()) }
}

/// Identifier of the macOS call window (`MessengerApp` declares it).
let callWindowID = "call"

private struct CallPresenter: ViewModifier {
    @Environment(AppModel.self) private var model
    #if os(macOS)
    @Environment(\.openWindow) private var openWindow
    @Environment(\.dismissWindow) private var dismissWindow
    #endif

    private var shownCall: CallHandleID? {
        model.callCenter.shown.flatMap { model.calls.call(for: $0) == nil ? nil : $0 }
    }
    private var shown: Bool { shownCall != nil }

    func body(content: Content) -> some View {
        #if os(macOS)
        // By call, not by "is there one": the window the user closed must open again for a call that follows at once.
        content.onChange(of: shownCall, initial: true) { _, call in
            if call != nil {
                openWindow(id: callWindowID)
                NSApplication.shared.activate(ignoringOtherApps: true)
            } else {
                dismissWindow(id: callWindowID)
            }
        }
        #else
        if UIDevice.current.userInterfaceIdiom == .pad {
            content.sheet(isPresented: .constant(shown)) { CallScreen().interactiveDismissDisabled() }
        } else {
            content.fullScreenCover(isPresented: .constant(shown)) { CallScreen() }
        }
        #endif
    }
}
