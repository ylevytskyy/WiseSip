import WiseSip

/// The counters the charts are drawn from, at one moment of a call.
public struct StatsSample: Equatable, Sendable {
    public var durationMs: UInt64
    public var audioReceived: UInt64
    public var audioLost: UInt64
    public var framesEncoded: UInt64
    public var framesDecoded: UInt64
    public var videoBytesSent: UInt64

    public init(
        durationMs: UInt64, audioReceived: UInt64 = 0, audioLost: UInt64 = 0, framesEncoded: UInt64 = 0,
        framesDecoded: UInt64 = 0, videoBytesSent: UInt64 = 0
    ) {
        self.durationMs = durationMs
        self.audioReceived = audioReceived
        self.audioLost = audioLost
        self.framesEncoded = framesEncoded
        self.framesDecoded = framesDecoded
        self.videoBytesSent = videoBytesSent
    }

    public init(_ s: CallStats) {
        self.init(
            durationMs: s.durationMs, audioReceived: s.audioRtpReceived, audioLost: s.audioRtpLost,
            framesEncoded: s.videoFramesEncoded, framesDecoded: s.videoFramesDecoded,
            videoBytesSent: s.videoBytesSent)
    }
}

/// What happened between two samples, per second.
public struct StatsRates: Equatable, Sendable, Identifiable {
    /// The call's time at the later sample, in seconds.
    public var second: Double
    public var videoKbitOut: Double
    public var fpsOut: Double
    public var fpsIn: Double
    public var audioPacketsIn: Double
    /// Lost audio packets as a share of those due in the interval, 0 to 100.
    public var lossPercent: Double

    public var id: Double { second }
}

/// Turns the running call's counters into rates, keeping the newest `capacity` of them.
public struct StatsHistory: Equatable, Sendable {
    public private(set) var rates: [StatsRates] = []
    public let capacity: Int
    private var last: StatsSample?

    public init(capacity: Int = 60) {
        self.capacity = capacity
    }

    public var latest: StatsRates? { rates.last }

    /// Lost audio packets as a share of all that were due so far; nil before the first sample.
    public var totalLossPercent: Double? {
        guard let last else { return nil }
        let due = last.audioReceived + last.audioLost
        return due == 0 ? 0 : Double(last.audioLost) * 100 / Double(due)
    }

    public mutating func reset() {
        rates = []
        last = nil
    }

    public mutating func append(_ sample: StatsSample) {
        guard let previous = last else {
            last = sample
            return
        }
        if sample.durationMs < previous.durationMs {
            // Another call's clock.
            rates = []
            last = sample
            return
        }
        guard sample.durationMs > previous.durationMs else { return }
        let seconds = Double(sample.durationMs - previous.durationMs) / 1000
        func delta(_ path: KeyPath<StatsSample, UInt64>) -> Double {
            let now = sample[keyPath: path], before = previous[keyPath: path]
            return now > before ? Double(now - before) : 0
        }
        let received = delta(\.audioReceived), lost = delta(\.audioLost)
        rates.append(
            StatsRates(
                second: Double(sample.durationMs) / 1000,
                videoKbitOut: delta(\.videoBytesSent) * 8 / 1000 / seconds,
                fpsOut: delta(\.framesEncoded) / seconds,
                fpsIn: delta(\.framesDecoded) / seconds,
                audioPacketsIn: received / seconds,
                lossPercent: received + lost == 0 ? 0 : lost * 100 / (received + lost)))
        if rates.count > capacity { rates.removeFirst(rates.count - capacity) }
        last = sample
    }
}
