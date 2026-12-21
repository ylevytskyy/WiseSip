#if os(iOS)
import Foundation
import PushKit

/// What a push says about the call (the gateway's push: `call_id`, `caller`, `caller_name`, `video`).
struct WakePush: Equatable, Sendable {
    var callID: String
    var caller: String
    var callerName: String
    var video: Bool

    /// The payload as the vendor delivers it: the fields at the top (the webhook, FCM) or under `wisesip` (APNs).
    /// Nil when there is no `call_id`.
    init?(payload: [AnyHashable: Any]) {
        let fields = (payload["wisesip"] as? [String: Any]) ?? payload as? [String: Any] ?? [:]
        guard let callID = fields["call_id"] as? String, !callID.isEmpty else { return nil }
        self.callID = callID
        caller = (fields["caller"] as? String) ?? ""
        callerName = (fields["caller_name"] as? String) ?? ""
        switch fields["video"] {
        case let flag as Bool: video = flag
        case let text as String: video = text == "true"
        default: video = false
        }
    }

    init(callID: String, caller: String, callerName: String = "", video: Bool) {
        self.callID = callID
        self.caller = caller
        self.callerName = callerName
        self.video = video
    }
}

/// The VoIP push registry (a test gives it a fake).
@MainActor protocol PushRegistering: AnyObject {
    /// The device's push token (hex), once the system has given it.
    var token: String? { get }
    /// Called with each new token.
    var onToken: (@MainActor (String) -> Void)? { get set }
    /// Called with each push; nil when the payload names no call. Returns once the call is reported to the system,
    /// after which the system may be told the push is handled.
    var onPush: (@MainActor (WakePush?) async -> Void)? { get set }
    func start()
}

/// `PKPushRegistry` for VoIP pushes, on the main queue.
@MainActor final class PushKitRegistry: NSObject, PushRegistering, PKPushRegistryDelegate {
    private var registry: PKPushRegistry?
    private(set) var token: String?
    var onToken: (@MainActor (String) -> Void)?
    var onPush: (@MainActor (WakePush?) async -> Void)?

    func start() {
        guard registry == nil else { return }
        let registry = PKPushRegistry(queue: .main)
        registry.delegate = self
        registry.desiredPushTypes = [.voIP]
        self.registry = registry
    }

    nonisolated func pushRegistry(_ registry: PKPushRegistry, didUpdate pushCredentials: PKPushCredentials, for type: PKPushType) {
        guard type == .voIP else { return }
        let hex = pushCredentials.token.map { String(format: "%02x", $0) }.joined()
        MainActor.assumeIsolated {
            token = hex
            onToken?(hex)
        }
    }

    nonisolated func pushRegistry(_ registry: PKPushRegistry, didInvalidatePushTokenFor type: PKPushType) {
        MainActor.assumeIsolated { token = nil }
    }

    nonisolated func pushRegistry(
        _ registry: PKPushRegistry, didReceiveIncomingPushWith payload: PKPushPayload, for type: PKPushType,
        completion: @escaping () -> Void
    ) {
        nonisolated(unsafe) let completion = completion
        let push = type == .voIP ? WakePush(payload: payload.dictionaryPayload) : nil
        MainActor.assumeIsolated {
            _ = Task { @MainActor in
                await onPush?(push)
                completion()
            }
        }
    }
}
#endif
