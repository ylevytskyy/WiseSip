import AVFoundation
import Foundation

/// A guard for the package's own tests, so that no test opens the Mac's or the phone's real camera, microphone,
/// speaker or audio session unless the person running them asks to (`WISESIP_TEST_REAL_DEVICES=1`).
///
/// The SDK never looks at its process to decide this. The guard is on only when the private variable
/// `WISESIP_INTERNAL_TEST_GUARD` is set, which only the package's `WiseSipTestGuard` target does (a C constructor
/// linked into our test bundles and nothing else); no app, and no customer's own test host, has it. It is read once,
/// here. With it a phone that is given no drivers gets silent ones, and a real device that would be opened is refused
/// (its start throws `Refused`, nothing is touched) and the run stops with a message naming it.
package enum DeviceHooks {
    private final class State: @unchecked Sendable {
        private let lock = NSLock()
        private var refusal: (@Sendable (String) -> Void)?

        /// The test guard, decided once from the private variable.
        let testHost: Bool =
            ProcessInfo.processInfo.environment["WISESIP_INTERNAL_TEST_GUARD"] == "1"
            && ProcessInfo.processInfo.environment["WISESIP_TEST_REAL_DEVICES"] != "1"

        var report: (@Sendable (String) -> Void)? { lock.withLock { refusal } }
        func set(report: (@Sendable (String) -> Void)?) { lock.withLock { refusal = report } }
    }

    private static let state = State()

    /// A real device that is refused.
    package struct Refused: Error, CustomStringConvertible {
        package let what: String
        package var description: String { "a real device was refused in a test run: \(what)" }
    }

    /// Replaces what happens when a real device would be opened in a test host (by default the run stops): a test of
    /// the guard itself. `nil` gives the default back.
    package static func refuseRealDevices(_ report: (@Sendable (String) -> Void)?) { state.set(report: report) }

    /// Whether the guard is on in this process (for the tests of the guard).
    package static var guardIsOn: Bool { state.testHost }

    static var silent: Bool { state.testHost }

    /// Asked just before a real device is opened; false: do not open it.
    static func mayOpen(_ what: String) -> Bool {
        guard state.testHost else { return true }
        if let report = state.report {
            report(what)
        } else {
            let message = "a test tried to open a real device (\(what)) and WISESIP_TEST_REAL_DEVICES is not set"
            FileHandle.standardError.write(Data((message + "\n").utf8))
            fatalError(message)
        }
        return false
    }
}

/// A speaker and microphone that do nothing.
final class SilentAudio: AudioDriving, @unchecked Sendable {
    func start(microphone: Bool, into sink: @escaping MicrophoneSink) async throws {}
    func stop() {}
    func play(_ samples: [Int16]) {}
}

/// A camera that captures nothing.
final class SilentCamera: CameraDriving, @unchecked Sendable {
    func start(into sink: @escaping FrameSink) async throws {}
    func stop() {}
    var session: AVCaptureSession? { nil }
}
