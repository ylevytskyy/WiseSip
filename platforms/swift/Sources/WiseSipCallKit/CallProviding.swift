#if os(iOS)
import AVFoundation
@preconcurrency import CallKit
import Foundation

/// How a call that is over is told to the system.
enum SystemEndReason: Sendable, Equatable { case remoteEnded, unanswered, failed }

/// What the controller asks of the system's provider and call controller (a test gives it a fake).
@MainActor protocol CallProviding: AnyObject {
    func reportIncoming(uuid: UUID, handle: String, hasVideo: Bool) async throws
    func requestStart(uuid: UUID, handle: String, hasVideo: Bool) async throws
    /// The app answered an incoming call itself: the system is asked to answer it, so that it activates the audio session.
    func requestAnswer(uuid: UUID) async throws
    func reportStartedConnecting(uuid: UUID)
    func reportConnected(uuid: UUID)
    func reportEnded(uuid: UUID, reason: SystemEndReason)
}

/// The real one: a `CXProvider` for what the app tells the system, a `CXCallController` for what it asks of it.
/// The provider's delegate (on the main queue) hands the system's actions to the controller.
@MainActor final class SystemCallProvider: CallProviding {
    private let provider: CXProvider
    private let callController = CXCallController()
    private let delegate = Delegate()

    init(configuration: CallKitConfiguration) {
        let config = CXProviderConfiguration()
        config.supportsVideo = configuration.supportsVideo
        config.maximumCallGroups = 1
        config.maximumCallsPerCallGroup = 1
        config.supportedHandleTypes = [.generic]
        config.ringtoneSound = configuration.ringtoneSound
        config.iconTemplateImageData = configuration.iconTemplateImageData
        provider = CXProvider(configuration: config)
        provider.setDelegate(delegate, queue: .main)
    }

    func attach(_ controller: SystemCallController) { delegate.controller = controller }

    func reportIncoming(uuid: UUID, handle: String, hasVideo: Bool) async throws {
        let update = CXCallUpdate()
        update.remoteHandle = CXHandle(type: .generic, value: handle)
        update.localizedCallerName = handle
        update.hasVideo = hasVideo
        try await provider.reportNewIncomingCall(with: uuid, update: update)
    }

    func requestStart(uuid: UUID, handle: String, hasVideo: Bool) async throws {
        let action = CXStartCallAction(call: uuid, handle: CXHandle(type: .generic, value: handle))
        action.isVideo = hasVideo
        try await callController.request(CXTransaction(action: action))
    }

    func requestAnswer(uuid: UUID) async throws {
        try await callController.request(CXTransaction(action: CXAnswerCallAction(call: uuid)))
    }

    func reportStartedConnecting(uuid: UUID) { provider.reportOutgoingCall(with: uuid, startedConnectingAt: nil) }
    func reportConnected(uuid: UUID) { provider.reportOutgoingCall(with: uuid, connectedAt: nil) }

    func reportEnded(uuid: UUID, reason: SystemEndReason) {
        let why: CXCallEndedReason =
            switch reason {
            case .remoteEnded: .remoteEnded
            case .unanswered: .unanswered
            case .failed: .failed
            }
        provider.reportCall(with: uuid, endedAt: nil, reason: why)
    }

    /// Runs on the main queue (see `setDelegate`).
    private final class Delegate: NSObject, CXProviderDelegate, @unchecked Sendable {
        weak var controller: SystemCallController?

        /// Does `action` on the controller; fulfils or fails the system's action by the answer.
        private func run(_ action: CXAction, _ mapped: SystemCallAction) {
            nonisolated(unsafe) let action = action
            Task { @MainActor in
                guard let controller = self.controller, await controller.perform(mapped) else { return action.fail() }
                action.fulfill()
            }
        }

        func providerDidReset(_ provider: CXProvider) {
            MainActor.assumeIsolated { controller?.providerDidReset() }
        }

        func provider(_ provider: CXProvider, perform action: CXStartCallAction) {
            run(action, .start(action.callUUID))
        }

        func provider(_ provider: CXProvider, perform action: CXAnswerCallAction) {
            run(action, .answer(action.callUUID))
        }

        func provider(_ provider: CXProvider, perform action: CXEndCallAction) {
            run(action, .end(action.callUUID))
        }

        func provider(_ provider: CXProvider, perform action: CXSetHeldCallAction) {
            run(action, .hold(action.callUUID, action.isOnHold))
        }

        func provider(_ provider: CXProvider, perform action: CXSetMutedCallAction) {
            run(action, .mute(action.callUUID, action.isMuted))
        }

        func provider(_ provider: CXProvider, perform action: CXPlayDTMFCallAction) {
            run(action, .dtmf(action.callUUID, action.digits))
        }

        func provider(_ provider: CXProvider, didActivate audioSession: AVAudioSession) {
            MainActor.assumeIsolated { controller?.audioSessionDidActivate() }
        }

        func provider(_ provider: CXProvider, didDeactivate audioSession: AVAudioSession) {
            MainActor.assumeIsolated { controller?.audioSessionDidDeactivate() }
        }
    }
}
#endif
