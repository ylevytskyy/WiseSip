import Foundation
import Testing

@testable import WiseSip

/// The guard that keeps every test away from a real device. No helper is used: the `WiseSipTestGuard` target's
/// constructor turns it on when this bundle loads, and the SDK reads that once.
@Suite(.serialized) struct TestDevicesTests {
    @Test(.disabled(if: TestDevices.real, "real devices are on for this run"))
    func aPhoneWithoutDriversGetsSilentOnesAndNoRealDeviceIsOpened() async throws {
        try #require(DeviceHooks.guardIsOn, "the guard is off: nothing here may touch a real driver")
        let drivers = MediaDrivers.system
        let audio = drivers.audio()
        let camera = drivers.camera()
        #expect(audio is SilentAudio)
        #expect(camera is SilentCamera)
    }

    @Test(.disabled(if: TestDevices.real, "real devices are on for this run"))
    func theGuardRefusesEveryRealDeviceBeforeItIsTouchedAndSaysSo() async throws {
        try #require(DeviceHooks.guardIsOn, "the guard is off: starting a real driver would open the device")
        final class Told: @unchecked Sendable {
            private let lock = NSLock()
            private var names: [String] = []
            func add(_ name: String) { lock.withLock { names.append(name) } }
            var all: [String] { lock.withLock { names } }
        }
        let told = Told()
        DeviceHooks.refuseRealDevices { told.add($0) }
        defer { DeviceHooks.refuseRealDevices(nil) }

        // Refused, not "permission denied": a test that expects a denied permission cannot pass on the guard.
        await #expect(throws: DeviceHooks.Refused.self) { try await AudioIO().start(microphone: false, into: { _ in }) }
        await #expect(throws: DeviceHooks.Refused.self) { try await CameraCapture().start(into: { _, _ in }) }
        #if os(iOS)
        #expect(throws: DeviceHooks.Refused.self) { try SystemAudioSession().setActive(true, options: []) }
        #endif
        #expect(told.all.count >= 2, "the guard was told: \(told.all)")
        #expect(told.all.contains { $0.contains("AudioIO") } && told.all.contains { $0.contains("CameraCapture") })
    }
}
