//! What a receiver measures about one source (RFC 3550 Appendix A.1, A.3 and A.8).

use crate::rtcp::ReportBlock;
use std::time::Instant;

/// A sequence number this far ahead of the highest one is a restart, not loss (Appendix A.1).
const MAX_DROPOUT: u16 = 3000;
/// A sequence number up to this far behind the highest one is a late or duplicate packet.
const MAX_MISORDER: u16 = 100;

#[derive(Debug, Clone)]
pub struct ReceiveStats {
    clock_rate: u32,
    /// The first sequence number of the current run, the highest one, and the count of wraps
    /// shifted into the high 16 bits.
    run: Option<(u16, u16, u32)>,
    received: u64,
    /// Expected and received counts at the previous report, for the lost fraction.
    expected_prior: u64,
    received_prior: u64,
    /// When the first packet arrived; arrival times are counted from here.
    epoch: Option<Instant>,
    /// Arrival time minus RTP timestamp of the previous packet, in timestamp units.
    transit: Option<f64>,
    jitter: f64,
    /// The last sender report: the middle 32 bits of its NTP timestamp, and when it arrived.
    sender_report: Option<(u32, Instant)>,
}

impl ReceiveStats {
    /// `clock_rate` is the RTP timestamp rate of the stream, 8000 for G.711.
    pub fn new(clock_rate: u32) -> Self {
        ReceiveStats {
            clock_rate,
            run: None,
            received: 0,
            expected_prior: 0,
            received_prior: 0,
            epoch: None,
            transit: None,
            jitter: 0.0,
            sender_report: None,
        }
    }

    /// Count one received packet.
    pub fn on_packet(&mut self, sequence: u16, rtp_timestamp: u32, arrival: Instant) {
        self.count(sequence);

        // Appendix A.8: the difference in transit time between consecutive packets, smoothed.
        let epoch = *self.epoch.get_or_insert(arrival);
        let arrival_units =
            arrival.saturating_duration_since(epoch).as_secs_f64() * f64::from(self.clock_rate);
        let transit = arrival_units - f64::from(rtp_timestamp);
        if let Some(previous) = self.transit {
            // The RTP timestamp is a 32-bit counter with a random start: take the
            // difference modulo 2^32, as the unsigned arithmetic of Appendix A.8 does.
            const WRAP: f64 = 4_294_967_296.0;
            let d = ((transit - previous + WRAP / 2.0).rem_euclid(WRAP) - WRAP / 2.0).abs();
            self.jitter += (d - self.jitter) / 16.0;
        }
        self.transit = Some(transit);
    }

    /// Count one received packet that shares the sequence space but not the timing of the
    /// stream, such as a telephone-event packet (RFC 4733: several packets of one event carry
    /// one timestamp): it counts as received and moves the sequence accounting, and leaves the
    /// jitter estimate alone.
    pub fn on_untimed_packet(&mut self, sequence: u16) {
        self.count(sequence);
    }

    fn count(&mut self, sequence: u16) {
        match &mut self.run {
            None => self.run = Some((sequence, sequence, 0)),
            Some((_, max, cycles)) => {
                let ahead = sequence.wrapping_sub(*max);
                if ahead < MAX_DROPOUT {
                    // In order, perhaps with a gap. A smaller number means the counter wrapped.
                    if sequence < *max {
                        // Only 16 bits of wraps fit beside the sequence number.
                        *cycles = cycles.wrapping_add(1 << 16);
                    }
                    *max = sequence;
                } else if ahead <= u16::MAX - MAX_MISORDER {
                    // Far away in either direction: the sender restarted its numbering.
                    self.run = Some((sequence, sequence, 0));
                    self.received = 0;
                    self.expected_prior = 0;
                    self.received_prior = 0;
                }
                // Otherwise it is a late or duplicate packet: it counts as received only.
            }
        }
        self.received += 1;
    }

    /// Note a sender report from the source, for the round-trip fields of our next report.
    pub fn on_sender_report(&mut self, ntp: u64, arrival: Instant) {
        self.sender_report = Some(((ntp >> 16) as u32, arrival));
    }

    pub fn received(&self) -> u64 {
        self.received
    }

    /// Packets expected minus packets received; negative when duplicates arrived.
    pub fn lost(&self) -> i64 {
        self.expected() as i64 - self.received as i64
    }

    /// Interarrival jitter in timestamp units.
    pub fn jitter(&self) -> u32 {
        self.jitter as u32
    }

    fn extended_highest(&self) -> u32 {
        self.run
            .map_or(0, |(_, max, cycles)| cycles + u32::from(max))
    }

    fn expected(&self) -> u64 {
        self.run.map_or(0, |(base, _, _)| {
            // 32-bit arithmetic, as in Appendix A.3: the extended number wraps with the
            // count of cycles, and the difference must wrap with it instead of underflowing.
            u64::from(
                self.extended_highest()
                    .wrapping_sub(u32::from(base))
                    .wrapping_add(1),
            )
        })
    }

    /// The report block about this source, as of `now`. The lost fraction covers the time
    /// since the previous call.
    pub fn report_block(&mut self, ssrc: u32, now: Instant) -> ReportBlock {
        let expected = self.expected();
        let expected_interval = expected.saturating_sub(self.expected_prior);
        let received_interval = self.received.saturating_sub(self.received_prior);
        self.expected_prior = expected;
        self.received_prior = self.received;
        let lost_interval = expected_interval.saturating_sub(received_interval);
        // Nothing expected in the interval means nothing lost in it.
        let fraction_lost = (lost_interval << 8)
            .checked_div(expected_interval)
            .unwrap_or(0)
            .min(255) as u8;
        let (last_sr, delay_since_last_sr) = self.sender_report.map_or((0, 0), |(lsr, at)| {
            let delay = now.saturating_duration_since(at).as_secs_f64() * 65_536.0;
            (lsr, delay.min(f64::from(u32::MAX)) as u32)
        });
        ReportBlock {
            ssrc,
            fraction_lost,
            // 24 bits on the wire.
            cumulative_lost: self.lost().clamp(-(1 << 23), (1 << 23) - 1) as i32,
            highest_sequence: self.extended_highest(),
            jitter: self.jitter(),
            last_sr,
            delay_since_last_sr,
        }
    }
}
