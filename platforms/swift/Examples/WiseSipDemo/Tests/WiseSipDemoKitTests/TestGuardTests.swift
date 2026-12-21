import Foundation
import Testing

/// The SDK's device guard is on in this test bundle: the target compiles WiseSipTestGuard's guard.c, whose constructor sets
/// the variable the SDK's DeviceHooks reads, so no test here can open a real camera, microphone or audio session.
@Suite struct DemoKitTestGuardTests {
    @Test(.disabled(if: ProcessInfo.processInfo.environment["WISESIP_TEST_REAL_DEVICES"] == "1", "real devices are on for this run"))
    func theDeviceGuardIsOnInThisTargetWithoutAnyHelper() {
        #expect(ProcessInfo.processInfo.environment["WISESIP_INTERNAL_TEST_GUARD"] == "1")
    }
}
