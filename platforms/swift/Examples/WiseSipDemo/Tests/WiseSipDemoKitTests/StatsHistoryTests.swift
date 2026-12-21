import Testing
@testable import WiseSipDemoKit

@Suite struct StatsHistoryTests {
    @Test func theFirstSampleGivesNoRate() {
        var h = StatsHistory()
        h.append(StatsSample(durationMs: 1000, videoBytesSent: 50_000))
        #expect(h.rates.isEmpty)
        #expect(h.latest == nil)
    }

    @Test func ratesAreDeltasOverTheTimeBetweenSamples() {
        var h = StatsHistory()
        h.append(StatsSample(durationMs: 1000, audioReceived: 50, framesEncoded: 15, framesDecoded: 14, videoBytesSent: 100_000))
        h.append(StatsSample(durationMs: 3000, audioReceived: 150, framesEncoded: 45, framesDecoded: 40, videoBytesSent: 325_000))
        let r = try! #require(h.latest)
        #expect(r.second == 3)
        #expect(r.videoKbitOut == 900)  // 225 000 bytes in 2 s
        #expect(r.fpsOut == 15)
        #expect(r.fpsIn == 13)
        #expect(r.audioPacketsIn == 50)
        #expect(r.lossPercent == 0)
    }

    @Test func lossIsTheShareOfTheIntervalsExpectedPackets() {
        var h = StatsHistory()
        h.append(StatsSample(durationMs: 1000, audioReceived: 50, audioLost: 0))
        h.append(StatsSample(durationMs: 2000, audioReceived: 95, audioLost: 5))
        #expect(h.latest?.lossPercent == 10)
        #expect(h.totalLossPercent == 5)
    }

    @Test func aSampleThatDoesNotAdvanceIsIgnored() {
        var h = StatsHistory()
        h.append(StatsSample(durationMs: 1000))
        h.append(StatsSample(durationMs: 2000, framesEncoded: 15))
        h.append(StatsSample(durationMs: 2000, framesEncoded: 15))
        #expect(h.rates.count == 1)
    }

    @Test func aClockThatWentBackStartsANewCall() {
        var h = StatsHistory()
        h.append(StatsSample(durationMs: 5000, framesEncoded: 75))
        h.append(StatsSample(durationMs: 6000, framesEncoded: 90))
        h.append(StatsSample(durationMs: 1000, framesEncoded: 10))
        #expect(h.rates.isEmpty)
        h.append(StatsSample(durationMs: 2000, framesEncoded: 25))
        #expect(h.latest?.fpsOut == 15)
    }

    @Test func aCounterThatWentBackCountsAsZero() {
        var h = StatsHistory()
        h.append(StatsSample(durationMs: 1000, framesDecoded: 30))
        h.append(StatsSample(durationMs: 2000, framesDecoded: 10))
        #expect(h.latest?.fpsIn == 0)
    }

    @Test func onlyTheNewestRatesAreKept() {
        var h = StatsHistory(capacity: 3)
        for i in 1...10 { h.append(StatsSample(durationMs: UInt64(i) * 1000)) }
        #expect(h.rates.count == 3)
        #expect(h.rates.map(\.second) == [8, 9, 10])
    }
}
