#if os(iOS)
import Foundation
import UIKit

/// Tells when the app goes to the background and comes back. `PushCalls` unregisters the phone in the background (so
/// that the gateway pushes for the next call) and registers it again in the foreground.
@MainActor final class AppLifecycle {
    private var observers: [any NSObjectProtocol] = []
    private let center: NotificationCenter

    /// `onBackground` runs while the system gives the app time to finish (a background task of UIKit covers it).
    init(
        center: NotificationCenter = .default, backgroundTask: Bool = true, onBackground: @escaping @MainActor () async -> Void,
        onActive: @escaping @MainActor () -> Void
    ) {
        self.center = center
        observers.append(
            center.addObserver(forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main) { _ in
                MainActor.assumeIsolated {
                    let task = backgroundTask ? UIApplication.shared.beginBackgroundTask(withName: "wisesip-unregister") : .invalid
                    Task { @MainActor in
                        await onBackground()
                        if task != .invalid { UIApplication.shared.endBackgroundTask(task) }
                    }
                }
            })
        observers.append(
            center.addObserver(forName: UIApplication.didBecomeActiveNotification, object: nil, queue: .main) { _ in
                MainActor.assumeIsolated { onActive() }
            })
    }

    func stop() {
        for observer in observers { center.removeObserver(observer) }
        observers = []
    }
}
#endif
