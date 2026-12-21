import Foundation
import Testing

import WiseSip

/// No helper: the guard is on in this test bundle by itself (the `WiseSipTestGuard` target's constructor).
@Suite struct ConformanceTestGuardTests {
    @Test(.disabled(if: ProcessInfo.processInfo.environment["WISESIP_TEST_REAL_DEVICES"] == "1", "real devices are on for this run"))
    func theDeviceGuardIsOnInThisTargetWithoutAnyHelper() {
        #expect(DeviceHooks.guardIsOn)
    }
}
