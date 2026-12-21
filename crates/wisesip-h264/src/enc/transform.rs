//! The forward 4x4 transform, the DC transforms and the quantiser: the encoder's side of clause 8.5, whose
//! inverse is [`crate::recon::transform`]. Nothing here is normative; a decoder only sees the levels.

use super::cavlc::MAX_LEVEL;
use crate::recon::transform::ZIGZAG_4X4;

/// The quantiser multipliers by `qp % 6` and the class of the position (both even, both odd, otherwise):
/// `2^15 * PF / Qstep`, the counterpart of the decoder's `normAdjust4x4`.
const MULTIPLIER: [[i64; 3]; 6] = [
    [13107, 5243, 8066],
    [11916, 4660, 7490],
    [10082, 4194, 6554],
    [9362, 3647, 5825],
    [8192, 3355, 5243],
    [7282, 2893, 4559],
];

/// The multiplier of the raster position `pos` of a 4x4 block.
fn multiplier(qp: i32, pos: usize) -> i64 {
    let class = match ((pos / 4) % 2, (pos % 4) % 2) {
        (0, 0) => 0,
        (1, 1) => 1,
        _ => 2,
    };
    MULTIPLIER[(qp % 6) as usize][class]
}

/// How far a coefficient must be on the way to the next level to take it: the quantiser's dead zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rounding {
    /// A third of a step is added before the division: the larger level past two thirds of the way.
    /// Intra residuals code cheaper that way for little error.
    Intra,
    /// A sixth of a step is added: the larger level past five sixths of the way. What an inter
    /// prediction leaves is mostly the noise of the picture before; coded with the intra rounding it
    /// never dies out, and a still scene costs bits in every picture.
    Inter,
}

/// `value * multiplier / 2^shift`, rounded with the dead zone of `rounding`. The level is held within
/// what CAVLC can code.
fn quantise_one(value: i64, multiplier: i64, shift: i32, rounding: Rounding) -> i32 {
    let offset = match rounding {
        Rounding::Intra => (1 << shift) / 3,
        Rounding::Inter => (1 << shift) / 6,
    };
    let level = ((value.abs() * multiplier + offset) >> shift).min(i64::from(MAX_LEVEL));
    (if value < 0 { -level } else { level }) as i32
}

/// The forward 4x4 core transform of a raster residual block.
pub(crate) fn forward_4x4(residual: &[i32; 16]) -> [i32; 16] {
    fn butterfly(x: [i32; 4]) -> [i32; 4] {
        let (a0, a1, a2, a3) = (x[0] + x[3], x[1] + x[2], x[1] - x[2], x[0] - x[3]);
        [a0 + a1, 2 * a3 + a2, a0 - a1, a3 - 2 * a2]
    }
    let mut rows = [0i32; 16];
    for row in 0..4 {
        let out = butterfly(std::array::from_fn(|i| residual[row * 4 + i]));
        rows[row * 4..row * 4 + 4].copy_from_slice(&out);
    }
    let mut w = [0i32; 16];
    for col in 0..4 {
        let out = butterfly(std::array::from_fn(|i| rows[i * 4 + col]));
        for (i, v) in out.into_iter().enumerate() {
            w[i * 4 + col] = v;
        }
    }
    w
}

/// Quantises the transform coefficients `w` of [`forward_4x4`] at `qp`: the 16 levels in scan order.
pub(crate) fn quantise(w: &[i32; 16], qp: i32, rounding: Rounding) -> [i32; 16] {
    std::array::from_fn(|k| {
        let pos = ZIGZAG_4X4[k];
        quantise_one(
            i64::from(w[pos]),
            multiplier(qp, pos),
            15 + qp / 6,
            rounding,
        )
    })
}

/// Transforms and quantises the DC coefficients of the 16 luma blocks of an Intra_16x16 macroblock at
/// `qp`. `dc[i * 4 + j]` is the DC coefficient of [`forward_4x4`] for the block in row `i` and column `j`;
/// the result is the Intra16x16DCLevel block in scan order.
pub(crate) fn quantise_luma_dc(dc: &[i32; 16], qp: i32) -> [i32; 16] {
    fn hadamard(x: [i64; 4]) -> [i64; 4] {
        let (a0, a1, a2, a3) = (x[0] + x[3], x[1] + x[2], x[1] - x[2], x[0] - x[3]);
        [a0 + a1, a3 + a2, a0 - a1, a3 - a2]
    }
    let mut rows = [0i64; 16];
    for row in 0..4 {
        let out = hadamard(std::array::from_fn(|i| i64::from(dc[row * 4 + i])));
        rows[row * 4..row * 4 + 4].copy_from_slice(&out);
    }
    let mut y = [0i64; 16];
    for col in 0..4 {
        let out = hadamard(std::array::from_fn(|i| rows[i * 4 + col]));
        for (i, v) in out.into_iter().enumerate() {
            y[i * 4 + col] = v;
        }
    }
    // The two extra bits of the shift take out the transform's gain of 4.
    std::array::from_fn(|k| {
        quantise_one(
            y[ZIGZAG_4X4[k]],
            multiplier(qp, 0),
            17 + qp / 6,
            Rounding::Intra,
        )
    })
}

/// Transforms and quantises the DC coefficients of the 4 blocks of one chroma component (raster order)
/// at the chroma `qp` (QP'c): the chroma DC levels in the same order.
pub(crate) fn quantise_chroma_dc(dc: &[i32; 4], qp: i32, rounding: Rounding) -> [i32; 4] {
    let c = dc.map(i64::from);
    [
        c[0] + c[1] + c[2] + c[3],
        c[0] - c[1] + c[2] - c[3],
        c[0] + c[1] - c[2] - c[3],
        c[0] - c[1] - c[2] + c[3],
    ]
    .map(|v| quantise_one(v, multiplier(qp, 0), 16 + qp / 6, rounding))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recon::transform::{chroma_dc, inverse_4x4, luma_dc, scale_block};

    /// xorshift32.
    struct Rng(u32);

    impl Rng {
        fn next(&mut self) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            self.0
        }
        /// A residual: the difference of two samples, with small differences as likely as large ones.
        fn residual(&mut self) -> i32 {
            let range = [2, 8, 32, 256][(self.next() % 4) as usize];
            (self.next() % (2 * range - 1)) as i32 - (range as i32 - 1)
        }
        fn block(&mut self) -> [i32; 16] {
            std::array::from_fn(|_| self.residual())
        }
    }

    /// The error of decoded residuals against their sources. At QP 10 the quantiser step is 2 and the
    /// dead zone lets a coefficient be off by up to two thirds of a step, so single samples are off by 2
    /// often and by 3 now and then (never by more with these seeds); the mean squared error is what shows
    /// a forward path that matches the inverse one (0.44 from the quantiser plus the rounding of the
    /// inverse transform; 0.52 measured).
    #[derive(Default)]
    struct Error {
        worst: i32,
        squared: i64,
        samples: i64,
    }

    impl Error {
        fn add(&mut self, source: &[i32; 16], decoded: &[i32; 16]) {
            for (a, b) in source.iter().zip(decoded) {
                self.worst = self.worst.max((a - b).abs());
                self.squared += i64::from((a - b).pow(2));
                self.samples += 1;
            }
        }
        fn assert_small(&self) {
            let mean_squared = self.squared as f64 / self.samples as f64;
            assert!(self.worst <= 3, "a sample is off by {}", self.worst);
            assert!(mean_squared < 0.6, "mean squared error {mean_squared}");
        }
    }

    /// The AC levels of `levels` as a block that takes its DC from elsewhere.
    fn decode_with_dc(levels: &[i32; 16], qp: i32, dc: i32) -> [i32; 16] {
        inverse_4x4(&scale_block(levels, qp, Some(dc)))
    }

    #[test]
    fn a_residual_block_survives_transform_and_quantiser_at_qp_10_with_a_small_error() {
        let mut rng = Rng(0x0BAD_5EED);
        let mut error = Error::default();
        for _ in 0..20_000 {
            let residual = rng.block();
            let levels = quantise(&forward_4x4(&residual), 10, Rounding::Intra);
            let decoded = inverse_4x4(&scale_block(&levels, 10, None));
            error.add(&residual, &decoded);
        }
        error.assert_small();
    }

    #[test]
    fn the_error_follows_the_quantiser_step_at_every_qp_remainder() {
        // The step doubles every 6 QP from 2 at QP 10. A dead zone of a third of a step gives a mean
        // squared error of a ninth of the step squared, plus the rounding of the inverse transform.
        for (qp, step) in [
            (10, 2.0),
            (11, 2.25),
            (12, 2.5),
            (13, 2.75),
            (14, 3.25),
            (15, 3.5),
        ] {
            let mut rng = Rng(0x5EED_0004);
            let mut error = Error::default();
            for _ in 0..5_000 {
                let residual = rng.block();
                let levels = quantise(&forward_4x4(&residual), qp, Rounding::Intra);
                error.add(&residual, &inverse_4x4(&scale_block(&levels, qp, None)));
            }
            let mean_squared = error.squared as f64 / error.samples as f64;
            let expected = step * step / 9.0 + 1.0 / 12.0;
            assert!(
                (expected * 0.85..expected * 1.15).contains(&mean_squared),
                "QP {qp}: mean squared error {mean_squared}, expected about {expected}"
            );
        }
    }

    #[test]
    fn an_intra_16x16_luma_residual_survives_the_dc_transform_at_qp_10_with_a_small_error() {
        let mut rng = Rng(0x5EED_0001);
        let mut error = Error::default();
        for _ in 0..2_000 {
            // 16 blocks by (row, column).
            let residual: [[i32; 16]; 16] = std::array::from_fn(|_| rng.block());
            let w = residual.map(|r| forward_4x4(&r));
            let dc_levels = quantise_luma_dc(&std::array::from_fn(|b| w[b][0]), 10);
            let dc = luma_dc(&dc_levels, 10);
            for (b, residual) in residual.iter().enumerate() {
                let decoded = decode_with_dc(&quantise(&w[b], 10, Rounding::Intra), 10, dc[b]);
                error.add(residual, &decoded);
            }
        }
        error.assert_small();
    }

    #[test]
    fn a_chroma_residual_survives_the_dc_transform_at_qp_10_with_a_small_error() {
        let mut rng = Rng(0x5EED_0002);
        let mut error = Error::default();
        for _ in 0..5_000 {
            let residual: [[i32; 16]; 4] = std::array::from_fn(|_| rng.block());
            let w = residual.map(|r| forward_4x4(&r));
            let dc_levels =
                quantise_chroma_dc(&std::array::from_fn(|b| w[b][0]), 10, Rounding::Intra);
            let dc = chroma_dc(&dc_levels, 10);
            for (b, residual) in residual.iter().enumerate() {
                let decoded = decode_with_dc(&quantise(&w[b], 10, Rounding::Intra), 10, dc[b]);
                error.add(residual, &decoded);
            }
        }
        error.assert_small();
    }

    /// The quantiser step at `qp`: it doubles every 6 QP.
    fn step(qp: i32) -> f64 {
        [0.625, 0.6875, 0.8125, 0.875, 1.0, 1.125][(qp % 6) as usize] * f64::from(1 << (qp / 6))
    }

    #[test]
    fn the_error_stays_within_the_quantiser_step_on_all_three_paths_at_every_qp() {
        // A coefficient is off by at most two thirds of a step, whether it keeps a level or falls into the
        // dead zone: a mean squared error of at most 4/27 of the step squared, plus the inverse
        // transform's rounding. A DC path scaled wrongly at any QP is off by far more.
        for qp in 10..=51 {
            let mut rng = Rng(0x5EED_0005 + qp as u32);
            let mut errors = [Error::default(), Error::default(), Error::default()];
            for _ in 0..300 {
                let residual: [[i32; 16]; 16] = std::array::from_fn(|_| rng.block());
                let w = residual.map(|r| forward_4x4(&r));
                let luma = luma_dc(&quantise_luma_dc(&std::array::from_fn(|b| w[b][0]), qp), qp);
                let chroma = chroma_dc(
                    &quantise_chroma_dc(&std::array::from_fn(|b| w[b][0]), qp, Rounding::Intra),
                    qp,
                );
                for (b, residual) in residual.iter().enumerate() {
                    let levels = quantise(&w[b], qp, Rounding::Intra);
                    errors[0].add(residual, &inverse_4x4(&scale_block(&levels, qp, None)));
                    errors[1].add(residual, &decode_with_dc(&levels, qp, luma[b]));
                    if b < 4 {
                        errors[2].add(residual, &decode_with_dc(&levels, qp, chroma[b]));
                    }
                }
            }
            let bound = step(qp) * step(qp) * 4.0 / 27.0 * 1.1 + 0.2;
            for (path, error) in ["one block", "luma DC", "chroma DC"].iter().zip(&errors) {
                let mean_squared = error.squared as f64 / error.samples as f64;
                assert!(
                    mean_squared < bound,
                    "QP {qp}, {path}: mean squared error {mean_squared}, bound {bound}"
                );
            }
        }
    }

    #[test]
    fn a_level_never_exceeds_what_cavlc_can_code() {
        // The largest residual, 255 in every sample, at the finest quantiser: the DC of DCs would be
        // 6528.
        let w = forward_4x4(&[255; 16]);
        assert_eq!(w[0], 4080);
        assert_eq!(quantise_luma_dc(&[w[0]; 16], 0)[0], MAX_LEVEL);
        assert_eq!(quantise_luma_dc(&[-w[0]; 16], 0)[0], -MAX_LEVEL);
    }

    #[test]
    fn a_coarser_quantiser_gives_smaller_levels_and_a_larger_error() {
        let mut rng = Rng(0x5EED_0003);
        let mut squared_error = [0i64; 3];
        let mut magnitude = [0i64; 3];
        for _ in 0..2_000 {
            let residual = rng.block();
            let w = forward_4x4(&residual);
            for (i, qp) in [10, 28, 51].into_iter().enumerate() {
                let levels = quantise(&w, qp, Rounding::Intra);
                let decoded = inverse_4x4(&scale_block(&levels, qp, None));
                squared_error[i] += residual
                    .iter()
                    .zip(&decoded)
                    .map(|(a, b)| i64::from((a - b).pow(2)))
                    .sum::<i64>();
                magnitude[i] += levels.iter().map(|l| i64::from(l.abs())).sum::<i64>();
            }
        }
        assert!(squared_error[0] < squared_error[1] && squared_error[1] < squared_error[2]);
        assert!(magnitude[0] > magnitude[1] && magnitude[1] > magnitude[2]);
    }
}
