//! Macroblocks of a P slice: P_Skip, an inter macroblock of one to sixteen partitions, or an intra
//! macroblock where the reference predicts badly; the skip runs, the vector differences and the inter
//! residual (clauses 7.3.4 and 7.3.5 in reverse).

use super::bitwriter::BitWriter;
use super::cavlc::write_residual_block;
use super::intra::{
    SLICE, bit_cost, block_coefficients, choose_intra, quantise_chroma, sad, write_chroma_residual,
    write_intra,
};
use super::motion;
use super::transform::{Rounding, quantise};
use crate::cavlc::ResidualBlock;
use crate::mb::inter::{INTER_CODED_BLOCK_PATTERN, InterMacroblock};
use crate::mb::intra::{PcmSamples, luma_block_position};
use crate::recon::inter_pred::{predict_chroma, predict_luma};
use crate::recon::{MbInfo, Picture, PictureBuilder};

/// What Table 7-13 adds to the `mb_type` of an intra macroblock in a P slice.
pub(super) const INTRA_MB_TYPE_OFFSET: u32 = 5;

/// A macroblock is skipped without a search when the skip vector's prediction error, luma and chroma, is
/// under the price of this many bits: about half a quantiser step for each 4x4 luma block.
const SKIP_COST_IN_BITS: u32 = 24;

/// An intra macroblock is tried only when the best vector leaves a luma prediction error above this
/// many per sample; below it the reference predicts well and the trial would be wasted time.
const INTRA_TRIAL_ERROR_PER_SAMPLE: u32 = 4;

/// The partitions of a macroblock are tried only when the 16x16 vector leaves one quarter of the
/// macroblock with more than this many times the prediction error of the best quarter plus the price
/// of [`SPLIT_MARGIN_IN_BITS`] bits: one vector fits such a macroblock unevenly, which is what a second
/// motion inside it looks like. Evenly spread error is noise or texture, and more vectors do not help.
const SPLIT_ERROR_RATIO: u32 = 2;
const SPLIT_MARGIN_IN_BITS: u32 = 8;

/// The bits of `mb_type` in a P slice beyond the one bit of P_L0_16x16, for that, the two halved shapes
/// and P_8x8; and the bits of `sub_mb_type` for 8x8, 8x4, 4x8 and 4x4: `ue(v)` of 0, of 1 or 2, and of 3.
const MB_TYPE_BITS: [u32; 4] = [0, 2, 2, 4];
const SUB_MB_TYPE_BITS: [u32; 4] = [1, 3, 3, 5];

/// `(x, y, width, height)` in luma samples, relative to the macroblock.
type Rect = (usize, usize, usize, usize);

/// The sub-partitions of the 8x8 block at `(x, y)` for `sub_mb_type`, in syntax order (Table 7-17).
fn sub_partitions(sub_mb_type: usize, (x, y): (usize, usize)) -> ([Rect; 4], usize) {
    match sub_mb_type {
        0 => ([(x, y, 8, 8); 4], 1),
        1 => (
            [(x, y, 8, 4), (x, y + 4, 8, 4), (0, 0, 0, 0), (0, 0, 0, 0)],
            2,
        ),
        2 => (
            [(x, y, 4, 8), (x + 4, y, 4, 8), (0, 0, 0, 0), (0, 0, 0, 0)],
            2,
        ),
        _ => (
            [
                (x, y, 4, 4),
                (x + 4, y, 4, 4),
                (x, y + 4, 4, 4),
                (x + 4, y + 4, 4, 4),
            ],
            4,
        ),
    }
}

/// One partition with its vector and the difference of that vector to its prediction.
#[derive(Clone, Copy)]
struct Part {
    rect: Rect,
    mv: [i32; 2],
    mvd: [i32; 2],
}

/// How a macroblock is cut into partitions, each with a vector.
#[derive(Clone, Copy)]
struct Motion {
    /// 0 P_L0_16x16, 1 P_L0_L0_16x8, 2 P_L0_L0_8x16, 3 P_8x8.
    mb_type: u32,
    sub_mb_type: [u8; 4],
    /// The partitions in syntax order; the first `count` are used.
    parts: [Part; 16],
    count: usize,
    /// The prediction error of the luma plus the price of the bits of the types and the vector
    /// differences.
    cost: u32,
}

impl Motion {
    fn parts(&self) -> &[Part] {
        &self.parts[..self.count]
    }
}

/// What a motion search of one macroblock needs.
struct Search<'a> {
    builder: &'a PictureBuilder,
    /// The luma of the reference picture, [`motion::pad`]ded.
    padded: &'a Picture,
    /// The luma of the macroblock.
    source: &'a [u8; 256],
    addr: usize,
    /// The top-left luma sample of the macroblock.
    origin: (i32, i32),
    lambda: u32,
    subsample: bool,
}

impl Search<'_> {
    /// Searches the partitions `rects` one after another, each from its own predicted vector and from
    /// `start`, and adds them to `motion` and to `cur`, the motion of the macroblock so far, which the
    /// prediction of the next partition reads. Returns their cost: prediction error and vector bits.
    fn search(
        &self,
        rects: &[Rect],
        start: [i32; 2],
        cur: &mut MbInfo,
        motion: &mut Motion,
    ) -> u32 {
        let mut total = 0;
        for &rect in rects {
            let mvp = self.builder.predicted_mv(self.addr, rect, 0, cur);
            let block = motion::Block {
                source: self.source,
                origin: self.origin,
                rect,
            };
            let (mv, cost) =
                motion::search(self.padded, &block, mvp, start, self.lambda, self.subsample);
            cur.set_motion(rect, mv);
            motion.parts[motion.count] = Part {
                rect,
                mv,
                mvd: [mv[0] - mvp[0], mv[1] - mvp[1]],
            };
            motion.count += 1;
            total += cost;
        }
        total
    }

    /// A macroblock of `mb_type` with nothing searched yet.
    fn empty(&self, mb_type: u32) -> (Motion, MbInfo) {
        let motion = Motion {
            mb_type,
            sub_mb_type: [0; 4],
            parts: [Part {
                rect: (0, 0, 0, 0),
                mv: [0, 0],
                mvd: [0, 0],
            }; 16],
            count: 0,
            cost: self.lambda * MB_TYPE_BITS[mb_type as usize],
        };
        (motion, MbInfo::new(SLICE, false))
    }

    /// The macroblock as one 16x16 partition, searched from no motion.
    fn whole(&self) -> Motion {
        let (mut motion, mut cur) = self.empty(0);
        motion.cost += self.search(&[(0, 0, 16, 16)], [0, 0], &mut cur, &mut motion);
        motion
    }

    /// The macroblock cut into the two partitions `rects` of `mb_type`, searched from the 16x16 vector
    /// `start`.
    fn halves(&self, mb_type: u32, rects: [Rect; 2], start: [i32; 2]) -> Motion {
        let (mut motion, mut cur) = self.empty(mb_type);
        motion.cost += self.search(&rects, start, &mut cur, &mut motion);
        motion
    }

    /// The macroblock as P_8x8, searched from the 16x16 vector `start`: each 8x8 block in turn takes
    /// the cheapest of its four shapes, the smaller ones searched from the vector of the 8x8 shape.
    fn quarters(&self, start: [i32; 2]) -> Motion {
        let (mut motion, mut cur) = self.empty(3);
        for b8 in 0..4 {
            let corner = ((b8 % 2) * 8, (b8 / 2) * 8);
            let (before, before_cur) = (motion, cur);
            let mut best: Option<(u32, Motion, MbInfo)> = None;
            let mut start = start;
            for (sub_mb_type, &type_bits) in SUB_MB_TYPE_BITS.iter().enumerate() {
                let (mut trial, mut trial_cur) = (before, before_cur);
                let (rects, count) = sub_partitions(sub_mb_type, corner);
                let cost = self.lambda * type_bits
                    + self.search(&rects[..count], start, &mut trial_cur, &mut trial);
                if sub_mb_type == 0 {
                    start = trial.parts[trial.count - 1].mv;
                }
                if best.as_ref().is_none_or(|&(least, ..)| cost < least) {
                    trial.sub_mb_type[b8] = sub_mb_type as u8;
                    best = Some((cost, trial, trial_cur));
                }
            }
            let (cost, chosen, chosen_cur) = best.expect("four shapes were tried");
            motion = chosen;
            motion.cost += cost;
            cur = chosen_cur;
        }
        motion
    }
}

/// The motion-compensated prediction of one macroblock.
struct Prediction {
    luma: [u8; 256],
    /// Cb then Cr.
    chroma: [[u8; 64]; 2],
}

/// Predicts the macroblock at `(mx, my)` (in macroblocks) from `reference` with the vectors of the
/// partitions `parts`, through the interpolation the reconstruction uses.
fn predict(reference: &Picture, mx: usize, my: usize, parts: &[Part]) -> Prediction {
    let mut prediction = Prediction {
        luma: [0; 256],
        chroma: [[0; 64]; 2],
    };
    let (x0, y0) = ((mx * 16) as i32, (my * 16) as i32);
    for &Part {
        rect: (px, py, pw, ph),
        mv,
        ..
    } in parts
    {
        let mut luma = [0u8; 256];
        let luma = &mut luma[..pw * ph];
        predict_luma(reference, x0 + px as i32, y0 + py as i32, pw, ph, mv, luma);
        for (row, samples) in luma.chunks_exact(pw).enumerate() {
            prediction.luma[(py + row) * 16 + px..][..pw].copy_from_slice(samples);
        }
        let (cx, cy, cw, ch) = (px / 2, py / 2, pw / 2, ph / 2);
        for (plane, out) in [&reference.cb, &reference.cr]
            .into_iter()
            .zip(&mut prediction.chroma)
        {
            let mut chroma = [0u8; 64];
            let chroma = &mut chroma[..cw * ch];
            predict_chroma(
                plane,
                reference.width / 2,
                reference.height / 2,
                x0 / 2 + cx as i32,
                y0 / 2 + cy as i32,
                cw,
                ch,
                mv,
                chroma,
            );
            for (row, samples) in chroma.chunks_exact(cw).enumerate() {
                out[(cy + row) * 8 + cx..][..cw].copy_from_slice(samples);
            }
        }
    }
    prediction
}

/// The 16x16 partition with the vector `mv`, for [`predict`].
fn whole(mv: [i32; 2]) -> [Part; 1] {
    [Part {
        rect: (0, 0, 16, 16),
        mv,
        mvd: [0, 0],
    }]
}

/// Whether the 16x16 prediction `prediction` of the luma `source` is uneven enough for partitions to be
/// worth a search (see [`SPLIT_ERROR_RATIO`]).
fn worth_splitting(prediction: &[u8; 256], source: &[u8; 256], lambda: u32) -> bool {
    let mut quarters = [0u32; 4];
    for (i, (&p, &s)) in prediction.iter().zip(source).enumerate() {
        quarters[(i / 128) * 2 + (i % 16) / 8] += u32::from(p.abs_diff(s));
    }
    let (least, most) = (
        quarters.into_iter().min().expect("four quarters"),
        quarters.into_iter().max().expect("four quarters"),
    );
    most > SPLIT_ERROR_RATIO * least + SPLIT_MARGIN_IN_BITS * lambda
}

/// Counts the macroblock at `addr` into the running skip run and reconstructs it as P_Skip.
fn skip(
    builder: &mut PictureBuilder,
    reference: &Picture,
    addr: usize,
    qp: i32,
    skip_run: &mut u32,
) {
    *skip_run += 1;
    builder.coeff_counts().mark_skipped(addr, SLICE);
    builder
        .reconstruct_pskip(addr, SLICE, qp, &[reference])
        .expect("the reference picture is there");
}

/// Writes the `mb_skip_run` that precedes a coded macroblock and starts the next run.
pub(super) fn end_skip_run(w: &mut BitWriter, skip_run: &mut u32) {
    w.put_ue(*skip_run);
    *skip_run = 0;
}

/// What the macroblocks of one P slice share.
pub(super) struct PSlice<'a> {
    /// The picture they predict from.
    pub(super) reference: &'a Picture,
    /// The luma of `reference`, [`motion::pad`]ded.
    pub(super) padded: &'a Picture,
    pub(super) qp: i32,
    /// Whether motion vectors go on from whole samples to half and quarter samples.
    pub(super) subsample: bool,
    /// Whether a macroblock may be cut into partitions smaller than 16x16.
    pub(super) partitions: bool,
}

/// Encodes the macroblock at `addr` of the P slice `slice`, whose source samples are `source`, and
/// reconstructs it in `builder`.
///
/// The macroblock is P_Skip when the skip vector predicts it almost exactly, or when the search ends on
/// the skip vector and no coefficient survives the quantiser; such a macroblock writes nothing and
/// counts into `skip_run`, which the next coded macroblock (or the caller, at the end of the slice)
/// writes. Otherwise it is P_L0_16x16 with the vector of the search, which goes on to half and quarter
/// samples with `subsample`; or, with `partitions`, the cheapest of that, two 16x8, two 8x16 and four
/// 8x8 blocks of any sub-partition shape, when one vector fits the macroblock unevenly; or intra when
/// that predicts better.
pub(super) fn encode_p_macroblock(
    w: &mut BitWriter,
    builder: &mut PictureBuilder,
    &PSlice {
        reference,
        padded,
        qp,
        subsample,
        partitions,
    }: &PSlice,
    source: &PcmSamples,
    addr: usize,
    skip_run: &mut u32,
) {
    let width_mbs = reference.width / 16;
    let (mx, my) = (addr % width_mbs, addr / width_mbs);
    let lambda = bit_cost(qp);

    let skip_mv = builder.predicted_pskip_mv(addr, SLICE);
    let skip_prediction = predict(reference, mx, my, &whole(skip_mv));
    let skip_error = sad(&skip_prediction.luma, &source.luma)
        + sad(&skip_prediction.chroma[0], &source.cb)
        + sad(&skip_prediction.chroma[1], &source.cr);
    if skip_error < SKIP_COST_IN_BITS * lambda {
        return skip(builder, reference, addr, qp, skip_run);
    }

    let search = Search {
        builder,
        padded,
        source: &source.luma,
        addr,
        origin: ((mx * 16) as i32, (my * 16) as i32),
        lambda,
        subsample,
    };
    let mut motion = search.whole();
    let mv = motion.parts[0].mv;
    let mut prediction = if mv == skip_mv {
        skip_prediction
    } else {
        predict(reference, mx, my, motion.parts())
    };
    if partitions && worth_splitting(&prediction.luma, &source.luma, lambda) {
        for trial in [
            search.halves(1, [(0, 0, 16, 8), (0, 8, 16, 8)], mv),
            search.halves(2, [(0, 0, 8, 16), (8, 0, 8, 16)], mv),
            search.quarters(mv),
        ] {
            if trial.cost < motion.cost {
                motion = trial;
            }
        }
        if motion.mb_type != 0 {
            prediction = predict(reference, mx, my, motion.parts());
        }
    }
    if motion.cost > INTRA_TRIAL_ERROR_PER_SAMPLE * 256 {
        let choice = choose_intra(builder, source, addr, qp, true);
        if choice.cost < motion.cost {
            end_skip_run(w, skip_run);
            return write_intra(w, builder, source, addr, qp, &choice, INTRA_MB_TYPE_OFFSET);
        }
    }

    // Luma bit `b` of the coded block pattern covers the four blocks of 8x8 block `b`.
    let mut levels = [[0i32; 16]; 16];
    let mut luma_pattern = 0u8;
    for (blk_idx, block) in levels.iter_mut().enumerate() {
        let (bx, by) = luma_block_position(blk_idx);
        *block = quantise(
            &block_coefficients(&source.luma, &prediction.luma, 16, bx, by),
            qp,
            Rounding::Inter,
        );
        if block.iter().any(|&level| level != 0) {
            luma_pattern |= 1 << (blk_idx / 4);
        }
    }
    let chroma = quantise_chroma(source, &prediction.chroma, 0, qp, Rounding::Inter);
    if motion.mb_type == 0 && mv == skip_mv && luma_pattern == 0 && chroma.pattern == 0 {
        return skip(builder, reference, addr, qp, skip_run);
    }

    end_skip_run(w, skip_run);
    let mut mb = InterMacroblock {
        mb_type: motion.mb_type,
        sub_mb_type: motion.sub_mb_type,
        ref_idx: [0; 4],
        mvd: [[0; 2]; 16],
        mvd_count: motion.count,
        coded_block_pattern: chroma.pattern << 4 | luma_pattern,
        mb_qp_delta: 0,
        luma: [ResidualBlock::EMPTY; 16],
        chroma_dc: [ResidualBlock::EMPTY; 2],
        chroma_ac: [[ResidualBlock::EMPTY; 4]; 2],
    };
    w.put_ue(mb.mb_type);
    if mb.mb_type == 3 {
        for sub_mb_type in mb.sub_mb_type {
            w.put_ue(u32::from(sub_mb_type));
        }
    }
    // One reference picture is active, so no ref_idx_l0 is sent.
    for (mvd, part) in mb.mvd.iter_mut().zip(motion.parts()) {
        *mvd = part.mvd;
        w.put_se(mvd[0]);
        w.put_se(mvd[1]);
    }
    let code_num = INTER_CODED_BLOCK_PATTERN
        .iter()
        .position(|&pattern| pattern == mb.coded_block_pattern)
        .expect("Table 9-4 holds every coded block pattern");
    w.put_ue(code_num as u32);
    if mb.coded_block_pattern != 0 {
        w.put_se(mb.mb_qp_delta);
    }

    let neighbours = builder.coeff_counts().neighbours(addr, SLICE);
    let mut luma_counts = [0u8; 16];
    for blk_idx in 0..16 {
        if luma_pattern & 1 << (blk_idx / 4) == 0 {
            continue;
        }
        let (bx, by) = luma_block_position(blk_idx);
        let nc = neighbours.luma(&luma_counts, bx, by);
        mb.luma[blk_idx] = write_residual_block(w, nc, 16, &levels[blk_idx]);
        luma_counts[by * 4 + bx] = mb.luma[blk_idx].total_coeff;
    }
    let chroma_counts;
    (mb.chroma_dc, mb.chroma_ac, chroma_counts) = write_chroma_residual(w, &neighbours, &chroma);
    builder
        .coeff_counts()
        .record(addr, SLICE, luma_counts, chroma_counts);
    builder
        .reconstruct_inter(addr, SLICE, &mb, qp, &[reference])
        .expect("the reference picture is there");
}
