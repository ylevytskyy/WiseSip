#if os(iOS)
import ObjectiveC
import WiseSip

private nonisolated(unsafe) var controllerKey: UInt8 = 0

extension Phone {
    /// Shows this phone's calls on the system's call screen and takes its actions (answer, end, hold, mute,
    /// DTMF) onto them. CallKit then activates the audio session, so the SDK stops doing it. The controller
    /// lives as long as the phone; a second call replaces the first.
    public func enableCallKit(_ configuration: CallKitConfiguration = .init()) {
        let provider = SystemCallProvider(configuration: configuration)
        let controller = SystemCallController(phone: self, provider: provider)
        provider.attach(controller)
        objc_setAssociatedObject(self, &controllerKey, controller, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
    }
}
#endif
