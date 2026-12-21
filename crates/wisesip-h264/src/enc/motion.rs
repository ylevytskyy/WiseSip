//! Motion search for one partition of a macroblock, from 16x16 down to 4x4. At whole-sample positions:
//! the sum of absolute differences straight on the reference plane, a diamond from the predicted vector
//! and from a second start. Then the best whole-sample vector alone is refined to half and to quarter
//! samples, through the interpolation the reconstruction uses.

use super::interpolate::Interpolation;
use crate::recon::Picture;

/// How far a vector may reach in each direction, in whole samples. The vertical range of level 3 (-256
/// to +255.75 samples) is far beyond it.
const RANGE: i32 = 16;

/// The points of the large diamond around a centre, then of the small one.
const LARGE_DIAMOND: [[i32; 2]; 8] = [
    [0, -2],
    [1, -1],
    [2, 0],
    [1, 1],
    [0, 2],
    [-1, 1],
    [-2, 0],
    [-1, -1],
];
const SMALL_DIAMOND: [[i32; 2]; 4] = [[0, -1], [1, 0], [0, 1], [-1, 0]];

/// How many samples [`pad`] adds on each side of the luma: a vector reaches [`RANGE`] samples, the
/// interpolation filter three more (two before, three after, one of them for a quarter-sample average).
pub(super) const PAD: usize = RANGE as usize + 8;

/// The luma of `reference` with [`PAD`] samples on each side, each repeating the nearest sample inside
/// the picture, which is what motion compensation reads outside it. The other planes stay empty.
pub(super) fn pad(reference: &Picture) -> Picture {
    let (width, height) = (reference.width, reference.height);
    let padded_width = width + 2 * PAD;
    let mut y = Vec::with_capacity(padded_width * (height + 2 * PAD));
    for row in 0..height + 2 * PAD {
        let from = row.saturating_sub(PAD).min(height - 1) * width;
        let line = &reference.y[from..from + width];
        y.extend(std::iter::repeat_n(line[0], PAD));
        y.extend_from_slice(line);
        y.extend(std::iter::repeat_n(line[width - 1], PAD));
    }
    Picture {
        width: padded_width,
        height: height + 2 * PAD,
        y,
        cb: Vec::new(),
        cr: Vec::new(),
    }
}

/// The displacements within [`RANGE`] of the origin that a descent has priced: one bit each.
#[derive(Default)]
struct Visited([u64; Visited::WORDS]);

impl Visited {
    const SIDE: usize = 2 * RANGE as usize + 1;
    const WORDS: usize = (Self::SIDE * Self::SIDE).div_ceil(64);

    /// Marks `d` (within [`RANGE`]); returns whether it was not marked before.
    fn insert(&mut self, d: [i32; 2]) -> bool {
        let at = (d[1] + RANGE) as usize * Self::SIDE + (d[0] + RANGE) as usize;
        let seen = self.0[at / 64] >> (at % 64) & 1 == 1;
        self.0[at / 64] |= 1 << (at % 64);
        !seen
    }
}

/// The bits of `se(v)` for `value` (clause 9.1).
fn se_bits(value: i32) -> u32 {
    let code_num = 2 * value.unsigned_abs() - u32::from(value > 0);
    2 * (code_num + 1).ilog2() + 1
}

/// The bits of the vector difference `mvd` in the stream.
pub(super) fn vector_bits(mvd: [i32; 2]) -> u32 {
    se_bits(mvd[0]) + se_bits(mvd[1])
}

/// A partition of a macroblock to search for.
#[derive(Clone, Copy)]
pub(super) struct Block<'a> {
    /// The luma samples of the whole macroblock.
    pub(super) source: &'a [u8; 256],
    /// The top-left luma sample of the macroblock in its picture.
    pub(super) origin: (i32, i32),
    /// `(x, y, width, height)` of the partition in luma samples, relative to the macroblock.
    pub(super) rect: (usize, usize, usize, usize),
}

impl Block<'_> {
    /// The top-left luma sample of the partition in its picture.
    fn position(&self) -> (i32, i32) {
        (
            self.origin.0 + self.rect.0 as i32,
            self.origin.1 + self.rect.1 as i32,
        )
    }

    /// The source samples of row `row` of the partition.
    fn row(&self, row: usize) -> &[u8] {
        let (px, py, pw, _) = self.rect;
        &self.source[(py + row) * 16 + px..][..pw]
    }

    /// The sum of absolute differences between the partition and `prediction`, its samples row by row.
    fn error(&self, prediction: &[u8]) -> u32 {
        let (_, _, pw, ph) = self.rect;
        (0..ph)
            .map(|row| sad(&prediction[row * pw..][..pw], self.row(row)))
            .sum()
    }
}

/// The sum of absolute differences of two rows of samples.
fn sad(a: &[u8], b: &[u8]) -> u32 {
    a.iter()
        .zip(b)
        .map(|(&a, &b)| u32::from(a.abs_diff(b)))
        .sum()
}

/// The sum of absolute differences between `block` and the block of `reference` whose top-left sample
/// is `(x, y)`. Positions outside the picture read the nearest sample inside it, as motion compensation
/// does. The sum stops growing once it is above `limit`: such a result only says "above `limit`".
fn sad_at(reference: &Picture, block: &Block, x: i32, y: i32, limit: u32) -> u32 {
    let (width, height) = (reference.width as i32, reference.height as i32);
    let (_, _, pw, ph) = block.rect;
    let mut total = 0;
    if x >= 0 && y >= 0 && x + pw as i32 <= width && y + ph as i32 <= height {
        if (pw, ph) == (16, 16) {
            // A whole macroblock, the common case: rows of a fixed length, which the compiler unrolls.
            for (row, source_row) in block.source.as_chunks::<16>().0.iter().enumerate() {
                let at = (y as usize + row) * reference.width + x as usize;
                let reference_row: &[u8; 16] = reference.y[at..at + 16]
                    .try_into()
                    .expect("16 samples of a row");
                total += reference_row
                    .iter()
                    .zip(source_row)
                    .map(|(&r, &s)| u32::from(r.abs_diff(s)))
                    .sum::<u32>();
                if total > limit {
                    break;
                }
            }
            return total;
        }
        for row in 0..ph {
            let at = (y as usize + row) * reference.width + x as usize;
            total += sad(&reference.y[at..at + pw], block.row(row));
            if total > limit {
                break;
            }
        }
    } else {
        for row in 0..ph {
            let line = (y + row as i32).clamp(0, height - 1) as usize * reference.width;
            for (column, &s) in block.row(row).iter().enumerate() {
                let r = reference.y[line + (x + column as i32).clamp(0, width - 1) as usize];
                total += u32::from(r.abs_diff(s));
            }
            if total > limit {
                break;
            }
        }
    }
    total
}

/// A whole-sample vector of a 16x16 block whose cost is under the price of this many bits is not
/// refined: the residual it leaves is already about as cheap as the bits a better vector could save.
/// The price of a bit follows the quantiser step, so the threshold does too; a smaller partition has
/// the share of it that its area is of a macroblock.
const REFINE_COST_IN_BITS: u32 = 120;

/// The eight neighbours of a position, in steps of one.
const NEIGHBOURS: [[i32; 2]; 8] = [
    [-1, -1],
    [0, -1],
    [1, -1],
    [-1, 0],
    [1, 0],
    [-1, 1],
    [0, 1],
    [1, 1],
];

/// Refines `best`, a vector in quarter samples and its cost as [`search`] counts it, for `block`: the
/// cheapest of the vector and its eight neighbours half a sample away, then the cheapest of that one
/// and its eight neighbours a quarter sample away. No vector reaches beyond [`RANGE`].
fn refine(
    padded: &Picture,
    block: &Block,
    mvp: [i32; 2],
    lambda: u32,
    mut best: ([i32; 2], u32),
) -> ([i32; 2], u32) {
    let (x0, y0) = block.position();
    let (_, _, pw, ph) = block.rect;
    let mut planes = Interpolation::new(padded, (x0, y0), (pw, ph));
    let mut prediction = [0u8; 256];
    let prediction = &mut prediction[..pw * ph];
    for step in [2, 1] {
        let centre = best.0;
        for offset in NEIGHBOURS {
            let mv = [centre[0] + step * offset[0], centre[1] + step * offset[1]];
            if mv[0].abs() > 4 * RANGE || mv[1].abs() > 4 * RANGE {
                continue;
            }
            let bits = lambda * vector_bits([mv[0] - mvp[0], mv[1] - mvp[1]]);
            if bits >= best.1 {
                continue;
            }
            planes.predict(mv, prediction);
            let cost = bits + block.error(prediction);
            if cost < best.1 {
                best = (mv, cost);
            }
        }
    }
    best
}

/// Searches the reference picture, given as its [`pad`]ded luma `padded`, for `block`. Returns the
/// vector in quarter samples and its cost: the sum of absolute differences plus `lambda` times the bits
/// of the difference to the predicted vector `mvp`.
///
/// The search walks downhill twice at whole samples, from the predicted vector and from `start` (a
/// vector in quarter samples: no motion for a macroblock, the vector of the larger shape for a part of
/// it), first on a large diamond and then on a small one, and keeps the cheaper end. With `subsample`
/// that vector is then refined to half and quarter samples, unless its cost is already under the price
/// of the block's share of [`REFINE_COST_IN_BITS`] bits.
pub(super) fn search(
    padded: &Picture,
    block: &Block,
    mvp: [i32; 2],
    start: [i32; 2],
    lambda: u32,
    subsample: bool,
) -> ([i32; 2], u32) {
    let (x0, y0) = block.position();
    // The cost of the displacement `d` in whole samples; above `limit` it is only known to be above.
    let cost = |d: [i32; 2], limit: u32| -> u32 {
        let bits = lambda * vector_bits([4 * d[0] - mvp[0], 4 * d[1] - mvp[1]]);
        if bits > limit {
            return bits;
        }
        // Every displacement is within `RANGE`, so the block is inside the padded picture.
        bits + sad_at(
            padded,
            block,
            x0 + d[0] + PAD as i32,
            y0 + d[1] + PAD as i32,
            limit - bits,
        )
    };
    let descend = |start: [i32; 2]| -> ([i32; 2], u32) {
        let mut best = (start, cost(start, u32::MAX));
        // The displacements priced so far. The best cost only falls, so a displacement priced once is
        // either the best or no cheaper than the best was then: it never beats it later, and pricing it
        // again would change nothing.
        let mut seen = Visited::default();
        seen.insert(start);
        for diamond in [&LARGE_DIAMOND[..], &SMALL_DIAMOND[..]] {
            loop {
                let centre = best.0;
                for offset in diamond {
                    let d = [centre[0] + offset[0], centre[1] + offset[1]];
                    if d[0].abs() > RANGE || d[1].abs() > RANGE || !seen.insert(d) {
                        continue;
                    }
                    let c = cost(d, best.1);
                    // Strictly cheaper: a move between equals would never end.
                    if c < best.1 {
                        best = (d, c);
                    }
                }
                if best.0 == centre {
                    break;
                }
            }
        }
        best
    };

    let whole =
        |mv: [i32; 2]| mv.map(|component| ((component + 2).div_euclid(4)).clamp(-RANGE, RANGE));
    let (predicted, start) = (whole(mvp), whole(start));
    let mut best = descend(predicted);
    if predicted != start {
        let from_start = descend(start);
        if from_start.1 < best.1 {
            best = from_start;
        }
    }
    let best = ([4 * best.0[0], 4 * best.0[1]], best.1);
    let (_, _, pw, ph) = block.rect;
    if subsample && best.1 * 256 >= REFINE_COST_IN_BITS * lambda * (pw * ph) as u32 {
        refine(padded, block, mvp, lambda, best)
    } else {
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recon::inter_pred::predict_luma;

    #[test]
    fn a_vector_difference_costs_the_bits_of_its_two_signed_exp_golomb_codes() {
        // se(v): 0 is "1"; +1 and -1 take 3 bits; +2 to -3 take 5; +4 to -7 take 7.
        assert_eq!(vector_bits([0, 0]), 2);
        assert_eq!(vector_bits([1, -1]), 6);
        assert_eq!(vector_bits([2, -3]), 10);
        assert_eq!(vector_bits([4, 0]), 8);
        assert_eq!(vector_bits([-7, 8]), 16);
    }

    /// A picture whose luma is `luma(x, y)`.
    fn picture(width: usize, height: usize, luma: impl Fn(i32, i32) -> u8) -> Picture {
        Picture {
            width,
            height,
            y: (0..height as i32)
                .flat_map(|y| (0..width as i32).map(|x| luma(x, y)).collect::<Vec<_>>())
                .collect(),
            cb: vec![128; width * height / 4],
            cr: vec![128; width * height / 4],
        }
    }

    /// One smooth bump in the middle of a 64x64 picture: the nearer a block is to its match, the
    /// smaller the difference, which is what a search that walks downhill needs.
    fn texture(x: i32, y: i32) -> u8 {
        let distance_squared = f64::from((x - 32).pow(2) + (y - 32).pow(2));
        (250.0 * (-distance_squared / 288.0).exp()) as u8
    }

    /// The macroblock `source` at `origin`, whole, as the block to search for.
    fn macroblock(source: &[u8; 256], origin: (i32, i32)) -> Block<'_> {
        Block {
            source,
            origin,
            rect: (0, 0, 16, 16),
        }
    }

    /// The 16x16 block of `luma` at `(x, y)`.
    fn block(luma: impl Fn(i32, i32) -> u8, x: i32, y: i32) -> [u8; 256] {
        std::array::from_fn(|i| luma(x + (i % 16) as i32, y + (i / 16) as i32))
    }

    #[test]
    fn the_sum_of_absolute_differences_reads_the_nearest_sample_for_positions_outside_the_picture()
    {
        let reference = picture(32, 32, |x, y| (x + 4 * y) as u8);
        let inside = block(|x, y| (x + 4 * y) as u8, 8, 8);
        assert_eq!(
            sad_at(&reference, &macroblock(&inside, (0, 0)), 8, 8, u32::MAX),
            0
        );
        assert_eq!(
            sad_at(&reference, &macroblock(&inside, (0, 0)), 9, 8, u32::MAX),
            256
        );
        // Two columns and one row outside: the block repeats the edge samples there.
        let clamped = |x: i32, y: i32| (x.clamp(0, 31) + 4 * y.clamp(0, 31)) as u8;
        let outside = block(clamped, 18, -1);
        assert_eq!(
            sad_at(&reference, &macroblock(&outside, (0, 0)), 18, -1, u32::MAX),
            0
        );
        assert_eq!(
            sad_at(
                &reference,
                &macroblock(&block(|_, _| 0, 0, 0), (0, 0)),
                18,
                17,
                u32::MAX
            ),
            (17..33)
                .flat_map(|y| (18..34).map(move |x| u32::from(clamped(x, y))))
                .sum::<u32>()
        );
    }

    #[test]
    fn the_search_finds_a_block_moved_by_whole_samples_from_either_start() {
        let reference = picture(64, 64, texture);
        // The block now at (24, 24) was at (24 + dx, 24 + dy) in the reference.
        for (dx, dy) in [(0, 0), (3, -2), (-7, 5), (16, -16), (-16, 16)] {
            let source = block(texture, 24 + dx, 24 + dy);
            for mvp in [[0, 0], [4 * dx, 4 * dy], [4 * dx + 6, 4 * dy - 5]] {
                let (mv, cost) = search(
                    &pad(&reference),
                    &macroblock(&source, (24, 24)),
                    mvp,
                    [0, 0],
                    4,
                    false,
                );
                assert_eq!(
                    mv,
                    [4 * dx, 4 * dy],
                    "moved by ({dx}, {dy}), predicted {mvp:?}"
                );
                assert_eq!(
                    cost,
                    4 * vector_bits([mv[0] - mvp[0], mv[1] - mvp[1]]),
                    "an exact match costs its vector bits alone"
                );
            }
        }
    }

    /// The texture between whole samples: `(x, y)` in quarter samples.
    fn texture_at_quarters(x: i32, y: i32) -> u8 {
        let (dx, dy) = (f64::from(x) / 4.0 - 32.0, f64::from(y) / 4.0 - 32.0);
        (250.0 * (-(dx * dx + dy * dy) / 288.0).exp()) as u8
    }

    /// The sum of absolute differences of `source` to the block at `(x0, y0)` of `reference` moved by
    /// `mv`, as the reconstruction predicts it.
    fn prediction_error(
        reference: &Picture,
        source: &[u8; 256],
        (x0, y0): (i32, i32),
        mv: [i32; 2],
    ) -> u32 {
        let mut prediction = [0u8; 256];
        predict_luma(reference, x0, y0, 16, 16, mv, &mut prediction);
        prediction
            .iter()
            .zip(source)
            .map(|(&p, &s)| u32::from(p.abs_diff(s)))
            .sum()
    }

    #[test]
    fn the_search_refines_to_a_block_moved_by_half_and_quarter_samples() {
        let reference = picture(64, 64, texture);
        // The block now at (24, 24) was `mv` quarter samples away in the reference, rendered there
        // from the texture's formula: each of the eight neighbours a quarter and half a sample away,
        // then further ones.
        let near = NEIGHBOURS.into_iter();
        let half = NEIGHBOURS.map(|[x, y]| [2 * x, 2 * y]).into_iter();
        let far = [[0, 3], [-5, 6], [7, -9], [13, 14], [-18, 3]].into_iter();
        for mv in near.chain(half).chain(far) {
            let source: [u8; 256] = std::array::from_fn(|i| {
                texture_at_quarters(
                    4 * (24 + (i % 16) as i32) + mv[0],
                    4 * (24 + (i / 16) as i32) + mv[1],
                )
            });
            for mvp in [[0, 0], mv] {
                let (found, cost) = search(
                    &pad(&reference),
                    &macroblock(&source, (24, 24)),
                    mvp,
                    [0, 0],
                    1,
                    true,
                );
                assert_eq!(found, mv, "predicted {mvp:?}");
                assert_eq!(
                    cost,
                    vector_bits([mv[0] - mvp[0], mv[1] - mvp[1]])
                        + prediction_error(&reference, &source, (24, 24), mv),
                    "the cost is the prediction error of the reconstruction plus the vector bits"
                );
                let (whole, whole_cost) = search(
                    &pad(&reference),
                    &macroblock(&source, (24, 24)),
                    mvp,
                    [0, 0],
                    1,
                    false,
                );
                assert_eq!(whole.map(|component| component % 4), [0, 0], "switched off");
                assert!(
                    cost < whole_cost,
                    "{cost} refined, {whole_cost} at whole samples"
                );
            }
        }
    }

    #[test]
    fn a_block_that_whole_samples_predict_within_the_price_of_120_bits_is_not_refined() {
        let reference = picture(64, 64, texture);
        // The block was half a sample to the right, and the prediction says so: the half-sample vector
        // has the smaller error and the fewer bits.
        let source: [u8; 256] = std::array::from_fn(|i| {
            texture_at_quarters(4 * (24 + (i % 16) as i32) + 2, 4 * (24 + (i / 16) as i32))
        });
        let whole = |lambda| {
            search(
                &pad(&reference),
                &macroblock(&source, (24, 24)),
                [2, 0],
                [0, 0],
                lambda,
                false,
            )
        };
        // Either whole-sample neighbour is half a sample from the prediction: a difference of 6 bits.
        let error = whole(1).1 - 6;
        assert!(error > 600, "the whole-sample error is {error}");
        // A price of a bit at which the whole-sample cost is about 95 bits: under 120, the vector stands.
        let lambda = error / 84;
        let (mv, cost) = search(
            &pad(&reference),
            &macroblock(&source, (24, 24)),
            [2, 0],
            [0, 0],
            lambda,
            true,
        );
        assert_eq!((mv, cost), whole(lambda));
        assert!(
            (85 * lambda..105 * lambda).contains(&cost),
            "{cost} at {lambda} a bit"
        );
        // A price at which it is about 150 bits: the search goes on to the half sample.
        let lambda = error / 144;
        let (mv, cost) = search(
            &pad(&reference),
            &macroblock(&source, (24, 24)),
            [2, 0],
            [0, 0],
            lambda,
            true,
        );
        assert!((145 * lambda..160 * lambda).contains(&whole(lambda).1));
        assert_eq!(mv, [2, 0]);
        assert!(cost < whole(lambda).1);
    }

    #[test]
    fn the_search_starts_at_the_predicted_vector_too() {
        // Stripes that repeat every 8 samples match at no motion and 8 samples on alike. With the
        // prediction 8 samples on, that match costs no vector difference; the walk from no motion
        // alone never leaves its own exact match.
        let stripes = |x: i32, _: i32| [40, 70, 110, 150, 180, 150, 110, 70][(x & 7) as usize];
        let reference = picture(64, 64, stripes);
        let source = block(stripes, 24, 24);
        assert_eq!(
            search(
                &pad(&reference),
                &macroblock(&source, (24, 24)),
                [32, 0],
                [0, 0],
                4,
                false
            ),
            ([32, 0], 8)
        );
        assert_eq!(
            search(
                &pad(&reference),
                &macroblock(&source, (24, 24)),
                [0, 0],
                [0, 0],
                4,
                false
            ),
            ([0, 0], 8)
        );
    }

    #[test]
    fn a_partition_is_searched_where_it_lies_in_the_macroblock_from_the_vector_it_is_given() {
        // A flat picture with one 4x4 patch, twelve samples to the right of where the partition lies:
        // the partition at (4, 4) of the macroblock at (16, 16), 4x4. The rest of the macroblock is
        // unlike anything in the picture and must not be read.
        let patch = |x: i32, y: i32| (150 + 20 * (x & 3) + 5 * (y & 3)) as u8;
        let reference = picture(64, 48, |x, y| {
            if (32..36).contains(&x) && (20..24).contains(&y) {
                patch(x, y)
            } else {
                90
            }
        });
        let source: [u8; 256] = std::array::from_fn(|i| {
            let (x, y) = ((i % 16) as i32, (i / 16) as i32);
            if (4..8).contains(&x) && (4..8).contains(&y) {
                patch(x, y)
            } else {
                255
            }
        });
        let partition = Block {
            source: &source,
            origin: (16, 16),
            rect: (4, 4, 4, 4),
        };
        // Within two samples of no motion the picture is flat: the walk from there goes nowhere.
        let error: u32 = (0..16).map(|i| 60 + 20 * (i % 4) + 5 * (i / 4)).sum();
        assert_eq!(
            search(&pad(&reference), &partition, [0, 0], [0, 0], 4, false),
            ([0, 0], 4 * 2 + error)
        );
        // From the vector of the larger shape, a quarter sample off the patch, it finds the patch: the
        // 13 bits of a difference of 48 and the one bit of 0.
        assert_eq!(
            search(&pad(&reference), &partition, [0, 0], [47, 1], 4, false),
            ([48, 0], 4 * 14)
        );
        // Refinement predicts the partition where it lies too: nothing beats the exact match.
        assert_eq!(
            search(&pad(&reference), &partition, [0, 0], [47, 1], 4, true),
            ([48, 0], 4 * 14)
        );
    }

    #[test]
    fn a_partition_is_refined_when_its_cost_is_above_its_share_of_the_price_of_120_bits() {
        // An 8x8 partition has a quarter of the threshold of a macroblock: 30 bits.
        let reference = picture(64, 64, texture);
        let source: [u8; 256] = std::array::from_fn(|i| {
            texture_at_quarters(4 * (24 + (i % 16) as i32) + 2, 4 * (24 + (i / 16) as i32))
        });
        let partition = Block {
            source: &source,
            origin: (24, 24),
            rect: (0, 8, 8, 8),
        };
        let whole = |lambda| search(&pad(&reference), &partition, [2, 0], [0, 0], lambda, false);
        let error = whole(1).1 - 6;
        assert!(error > 150, "the whole-sample error is {error}");
        // A price of a bit at which the whole-sample cost is about 26 bits: under 30, the vector stands.
        let lambda = error / 20;
        assert!((24 * lambda..30 * lambda).contains(&whole(lambda).1));
        assert_eq!(
            search(&pad(&reference), &partition, [2, 0], [0, 0], lambda, true),
            whole(lambda)
        );
        // A price at which it is about 40 bits: the search goes on to the half sample.
        let lambda = error / 34;
        assert!((36 * lambda..46 * lambda).contains(&whole(lambda).1));
        let (mv, cost) = search(&pad(&reference), &partition, [2, 0], [0, 0], lambda, true);
        assert_eq!(mv, [2, 0]);
        assert!(cost < whole(lambda).1);
    }

    #[test]
    fn the_search_stays_within_sixteen_samples() {
        let reference = picture(96, 96, texture);
        // The block was 20 samples to the right: out of reach, even with the prediction pointing there.
        let source = block(texture, 60, 40);
        let (mv, _) = search(
            &pad(&reference),
            &macroblock(&source, (40, 40)),
            [80, 0],
            [0, 0],
            4,
            false,
        );
        assert!(mv[0].abs() <= 64 && mv[1].abs() <= 64, "{mv:?}");
        // And 20 samples down.
        let source = block(texture, 40, 60);
        let (mv, _) = search(
            &pad(&reference),
            &macroblock(&source, (40, 40)),
            [0, 80],
            [0, 0],
            4,
            false,
        );
        assert!(mv[0].abs() <= 64 && mv[1].abs() <= 64, "{mv:?}");
        // Refinement does not step over the limit either. This block was 16 and three quarter samples
        // to the right and down, on the slope of the bump: 16 samples is the nearest in reach.
        let source: [u8; 256] = std::array::from_fn(|i| {
            texture_at_quarters(
                4 * (8 + (i % 16) as i32) + 67,
                4 * (8 + (i / 16) as i32) + 67,
            )
        });
        for mvp in [[67, 67], [64, 64]] {
            let (mv, _) = search(
                &pad(&reference),
                &macroblock(&source, (8, 8)),
                mvp,
                [0, 0],
                1,
                true,
            );
            assert_eq!(mv, [64, 64], "predicted {mvp:?}");
        }
        // The same block 15 and three quarter samples away is in reach.
        let source: [u8; 256] = std::array::from_fn(|i| {
            texture_at_quarters(
                4 * (8 + (i % 16) as i32) + 63,
                4 * (24 + (i / 16) as i32) - 63,
            )
        });
        let (mv, _) = search(
            &pad(&reference),
            &macroblock(&source, (8, 24)),
            [60, -60],
            [0, 0],
            1,
            true,
        );
        assert_eq!(mv, [63, -63]);
        // A vector at the limit one way is still refined the other way: 16 samples to the right and
        // three quarters of a sample up.
        let source: [u8; 256] = std::array::from_fn(|i| {
            texture_at_quarters(
                4 * (8 + (i % 16) as i32) + 64,
                4 * (24 + (i / 16) as i32) - 3,
            )
        });
        let (mv, _) = search(
            &pad(&reference),
            &macroblock(&source, (8, 24)),
            [64, 0],
            [0, 0],
            1,
            true,
        );
        assert_eq!(mv, [64, -3]);
    }

    #[test]
    fn the_price_of_the_vector_bits_keeps_the_search_at_the_prediction_on_a_flat_picture() {
        let reference = picture(64, 64, |_, _| 90);
        let source = [90; 256];
        assert_eq!(
            search(
                &pad(&reference),
                &macroblock(&source, (16, 16)),
                [12, -8],
                [0, 0],
                5,
                false
            ),
            ([12, -8], 10)
        );
        assert_eq!(
            search(
                &pad(&reference),
                &macroblock(&source, (16, 16)),
                [0, 0],
                [0, 0],
                5,
                false
            ),
            ([0, 0], 10)
        );
    }
}
