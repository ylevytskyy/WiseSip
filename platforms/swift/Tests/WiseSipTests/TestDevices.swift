import Foundation
import Testing

/// Real devices are opt-in: unless WISESIP_TEST_REAL_DEVICES=1 is set (by the person, never by a script), the SDK's own
/// guard (`DeviceHooks`, on in every test process) gives phones silent drivers and refuses a real device. A test that
/// exists to check a real device is enabled only with `TestDevices.real`.
enum TestDevices {
    static let real: Bool = ProcessInfo.processInfo.environment["WISESIP_TEST_REAL_DEVICES"] == "1"
    static let note: Comment = "opens the real device: set WISESIP_TEST_REAL_DEVICES=1 to run it"
}
