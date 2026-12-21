#if os(iOS)
import Foundation
import WiseSip
import WiseSipCallKit

/// What happens on a push: the call is shown on the system screen at once (iOS ends an app that does not report a call
/// for a VoIP push), the phone starts to register, and when the INVITE arrives it is tied to the call that is shown.
@MainActor final class WakeCoordinator {
    private let screen: SystemCallController
    private let ensurePhone: @MainActor () -> Void
    private let giveUpAfter: Duration
    private let sleep: @Sendable (Duration) async -> Void
    private let onGaveUp: @MainActor () -> Void
    /// The SIP Call-IDs of the pushes seen, so that a push that comes twice is answered as the second one.
    private var handled: Set<String> = []

    /// - Parameters:
    ///   - ensurePhone: makes sure the phone exists and registers (after the call is reported).
    ///   - giveUpAfter: how long the INVITE may take after the push; a test gives `sleep` a clock of its own.
    ///   - onGaveUp: the call was ended because no INVITE came.
    init(
        screen: SystemCallController, ensurePhone: @escaping @MainActor () -> Void, giveUpAfter: Duration = .seconds(10),
        sleep: @escaping @Sendable (Duration) async -> Void = { try? await Task.sleep(for: $0) },
        onGaveUp: @escaping @MainActor () -> Void = {}
    ) {
        self.screen = screen
        self.ensurePhone = ensurePhone
        self.giveUpAfter = giveUpAfter
        self.sleep = sleep
        self.onGaveUp = onGaveUp
    }

    /// Returns once the call is reported to the system: the push is then handled as far as PushKit is concerned.
    func handle(_ push: WakePush?) async {
        guard let push else { return await reportUnreadable() }
        let uuid = UUID()
        let handle = push.caller.isEmpty ? push.callerName : push.caller
        if !handled.insert(push.callID).inserted {
            // The same call again: the system must be told of it (a push without a reported call is a violation), and
            // the call is over for it at once.
            try? await screen.reportPushedCall(uuid: uuid, sipCallID: nil, caller: handle, video: push.video)
            screen.endPushedCall(uuid: uuid, failed: false)
            return
        }
        do {
            try await screen.reportPushedCall(uuid: uuid, sipCallID: push.callID, caller: handle, video: push.video)
        } catch {
            // The system refuses the call (do not disturb, say): the phone declines the INVITE when it arrives.
            ensurePhone()
            return
        }
        ensurePhone()
        let (screen, onGaveUp, sleep, wait) = (screen, onGaveUp, sleep, giveUpAfter)
        Task { @MainActor in
            await sleep(wait)
            guard !screen.hasCall(uuid: uuid) else { return }
            screen.endPushedCall(uuid: uuid, failed: true)
            onGaveUp()
        }
    }

    /// A push the app cannot read still needs a reported call: it is shown and ended at once.
    private func reportUnreadable() async {
        let uuid = UUID()
        try? await screen.reportPushedCall(uuid: uuid, sipCallID: nil, caller: "Unknown", video: false)
        screen.endPushedCall(uuid: uuid, failed: true)
    }
}
#endif
