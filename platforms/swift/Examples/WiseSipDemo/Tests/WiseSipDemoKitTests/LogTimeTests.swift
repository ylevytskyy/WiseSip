import Foundation
import Testing
@testable import WiseSipDemoKit

@Suite struct LogTimeTests {
    private let utc = TimeZone(identifier: "UTC")!
    /// 2026-12-05 15:04:05 UTC.
    private let afternoon = Date(timeIntervalSince1970: 1_796_483_045)

    @Test func anAfternoonTimeIsWrittenWith24Hours() {
        #expect(LogTime.string(afternoon, timeZone: utc) == "15:04:05")
    }

    @Test func midnightIsWrittenAsZeroHours() {
        let midnight = Date(timeIntervalSince1970: 1_796_428_800 + 7) // 2026-12-05 00:00:07 UTC
        #expect(LogTime.string(midnight, timeZone: utc) == "00:00:07")
    }

    @Test func theSameMomentIsWrittenInTheTimeZoneGiven() {
        let kyiv = TimeZone(identifier: "Europe/Kyiv")! // UTC+2 in December
        #expect(LogTime.string(afternoon, timeZone: kyiv) == "17:04:05")
    }
}
