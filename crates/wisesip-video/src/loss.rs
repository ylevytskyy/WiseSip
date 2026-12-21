//! The receiver's loss simulator: which incoming packets are dropped.
//!
//! A packet is dropped with the configured probability, only while the received stream time, read
//! off the incoming RTP timestamps from the first packet, is inside a window. The random numbers
//! come from a small seeded generator (splitmix64), so a run repeats exactly.

/// RTP clock rate of video, ticks per second.
const CLOCK_RATE: f64 = 90_000.0;

/// What the simulator did with one packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Verdict {
    pub in_window: bool,
    pub dropped: bool,
}

#[derive(Debug)]
pub(crate) struct LossSimulator {
    /// Drop threshold on the top 53 bits of a draw, out of 2^53.
    threshold: u64,
    /// The window in RTP ticks since the first packet: `from <= t < until`.
    from: i64,
    until: i64,
    state: u64,
    first_timestamp: Option<u32>,
}

impl LossSimulator {
    pub(crate) fn new(percent: f64, seed: u64, from_secs: f64, until_secs: f64) -> Self {
        let share = (percent / 100.0).clamp(0.0, 1.0);
        let ticks = |secs: f64| (secs * CLOCK_RATE).round() as i64;
        LossSimulator {
            threshold: (share * (1u64 << 53) as f64) as u64,
            from: ticks(from_secs),
            until: ticks(until_secs),
            state: seed,
            first_timestamp: None,
        }
    }

    /// Decide for the next packet, given its RTP timestamp. The first packet sets stream time 0.
    pub(crate) fn judge(&mut self, timestamp: u32) -> Verdict {
        let first = *self.first_timestamp.get_or_insert(timestamp);
        // Signed, so a packet older than the first (reordered) is before the window.
        let since_first = i64::from(timestamp.wrapping_sub(first) as i32);
        let in_window = (self.from..self.until).contains(&since_first);
        // A draw is spent only inside the window, so the window's start does not shift the rest.
        let dropped = in_window && self.next() >> 11 < self.threshold;
        Verdict { in_window, dropped }
    }

    /// splitmix64.
    fn next(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}
