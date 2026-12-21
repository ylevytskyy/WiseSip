//! Rate control: one QP per picture, moved by a proportional controller on a virtual buffer.
//!
//! The buffer fills with the bits of every picture and drains at the target rate, so its fullness is the
//! stream's excess over the target so far. The QP the buffer calls for is the first picture's QP plus
//! [`QP_PER_SECOND`] for every second of the target rate the buffer holds. A stream therefore settles
//! where the fullness stands still, which is where it runs at the target rate.

use super::{MAX_QP, MIN_QP};

/// The QP of a picture when the buffer is level, as it is before the first picture.
pub(super) const FIRST_PICTURE_QP: u8 = 30;
/// QP steps per second of the target rate held in the buffer.
const QP_PER_SECOND: i64 = 20;

/// The virtual buffer of one stream.
pub(super) struct RateControl {
    /// One second of the target rate, in the unit of `fullness`: `bitrate_bps * fps`.
    second: i64,
    bitrate_bps: i64,
    fps: i64,
    /// Bits written beyond the target so far, times `fps` (a picture's share of the target is then the
    /// whole number `bitrate_bps`). Held inside the range over which the QP moves, so that a long quiet
    /// or busy stretch is not paid back later.
    fullness: i64,
}

impl RateControl {
    pub(super) fn new(bitrate_bps: u32, fps: u32) -> RateControl {
        let (bitrate_bps, fps) = (i64::from(bitrate_bps), i64::from(fps));
        RateControl {
            second: bitrate_bps * fps,
            bitrate_bps,
            fps,
            fullness: 0,
        }
    }

    /// The QP of the next picture: the one the buffer calls for, to the nearest step.
    pub(super) fn qp(&self) -> u8 {
        let steps = 2 * QP_PER_SECOND * self.fullness + self.second;
        let qp = i64::from(FIRST_PICTURE_QP) + steps.div_euclid(2 * self.second);
        qp.clamp(i64::from(MIN_QP), i64::from(MAX_QP)) as u8
    }

    /// Accounts for a picture of `bytes` bytes over all its NAL units.
    pub(super) fn picture_written(&mut self, bytes: usize) {
        let bits = i64::try_from(bytes).unwrap_or(i64::MAX).saturating_mul(8);
        let lowest = self.fullness_at(MIN_QP);
        let highest = self.fullness_at(MAX_QP);
        self.fullness = self
            .fullness
            .saturating_add(bits.saturating_mul(self.fps) - self.bitrate_bps)
            .clamp(lowest, highest);
    }

    /// The fullness at which the QP is `qp`, to the step.
    fn fullness_at(&self, qp: u8) -> i64 {
        (i64::from(qp) - i64::from(FIRST_PICTURE_QP)) * self.second / QP_PER_SECOND
    }
}

/// How many QP steps should bring a picture of `bytes` bytes down to `cap` bytes, at least one: a
/// picture halves about every 6 steps.
pub(super) fn qp_steps_to_shrink(bytes: usize, cap: usize) -> u8 {
    let steps = (6.0 * (bytes as f64 / cap as f64).log2()).ceil();
    steps.clamp(1.0, f64::from(MAX_QP - MIN_QP)) as u8
}
