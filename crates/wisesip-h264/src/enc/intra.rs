//! Intra macroblocks, Intra16x16 and Intra4x4: the choice of the prediction modes, the residual, and the
//! macroblock writer (clause 7.3.5 in reverse). The chroma residual and the cost helpers also serve the
//! inter macroblocks of [`super::inter`].

use super::bitwriter::BitWriter;
use super::cavlc::write_residual_block;
use super::headers::CHROMA_QP_INDEX_OFFSET;
use super::transform::{Rounding, forward_4x4, quantise, quantise_chroma_dc, quantise_luma_dc};
use crate::cavlc::ResidualBlock;
use crate::mb::intra::{
    INTRA_CODED_BLOCK_PATTERN, Intra4x4Mode, IntraMacroblock, IntraPrediction, NcNeighbours,
    PcmSamples, luma_block_position,
};
use crate::recon::intra_pred::{predict_4x4, predict_16x16, predict_chroma};
use crate::recon::{MbInfo, PictureBuilder, chroma_qp};

/// The encoder writes one slice per picture.
pub(super) const SLICE: u32 = 0;

/// The sum of absolute differences between a prediction and the source.
pub(super) fn sad(prediction: &[u8], source: &[u8]) -> u32 {
    prediction
        .iter()
        .zip(source)
        .map(|(&p, &s)| u32::from(p.abs_diff(s)))
        .sum()
}

/// The transform coefficients of the 4x4 block at `(bx, by)` (in 4x4 units) of the difference between
/// `source` and `prediction`, both `width` samples wide.
pub(super) fn block_coefficients(
    source: &[u8],
    prediction: &[u8],
    width: usize,
    bx: usize,
    by: usize,
) -> [i32; 16] {
    forward_4x4(&std::array::from_fn(|i| {
        let at = (by * 4 + i / 4) * width + bx * 4 + i % 4;
        i32::from(source[at]) - i32::from(prediction[at])
    }))
}

/// The AC levels of a quantised block as an AC residual block's coefficients: index `k` is scan position
/// `k + 1`.
fn ac_levels(levels: &[i32; 16]) -> [i32; 16] {
    let mut ac = [0; 16];
    ac[..15].copy_from_slice(&levels[1..]);
    ac
}

/// The price of one bit in units of the sum of absolute differences at `qp`: mode choice minimises the
/// prediction error plus the bits of the mode times this. It doubles every 6 QP as the quantiser step
/// does, and is 1 from the lowest QP, 10, to QP 16. On the `moving` scene half and double this price both give larger
/// streams at QP 28 and 34, and no price at all gives the largest.
pub(super) fn bit_cost(qp: i32) -> u32 {
    (0.85 * 2f64.powf(f64::from(qp - 12) / 6.0)).round() as u32
}

/// The chroma half of a macroblock, the same for Intra16x16, Intra4x4 and inter macroblocks.
pub(super) struct Chroma {
    /// `intra_chroma_pred_mode`; 0 for an inter macroblock, which has none.
    mode: u8,
    /// The chroma coded block pattern: 0 nothing, 1 DC only, 2 DC and AC.
    pub(super) pattern: u8,
    /// Cb then Cr: the quantised DC levels, and the AC levels of each block as an AC residual block.
    dc: [[i32; 4]; 2],
    ac: [[[i32; 16]; 4]; 2],
}

/// Chooses the chroma prediction mode of the macroblock at `addr` with the smallest prediction error and
/// quantises the residual it leaves at the chroma QP of `qp`.
fn choose_chroma(builder: &PictureBuilder, source: &PcmSamples, addr: usize, qp: i32) -> Chroma {
    // A mode whose neighbours are missing does not predict; DC always does.
    let edges = [0, 1].map(|c| builder.intra_edge_chroma(addr, SLICE, c));
    let (_, mode, prediction) = (0..4u8)
        .filter_map(|mode| {
            let cb = predict_chroma(mode, &edges[0]).ok()?;
            let cr = predict_chroma(mode, &edges[1]).ok()?;
            Some((sad(&cb, &source.cb) + sad(&cr, &source.cr), mode, [cb, cr]))
        })
        .min_by_key(|&(cost, mode, _)| (cost, mode))
        .expect("DC prediction needs no neighbour");
    quantise_chroma(source, &prediction, mode, qp, Rounding::Intra)
}

/// Quantises at the chroma QP of `qp` the residual that `prediction` (Cb then Cr) leaves of the chroma
/// of `source`. `mode` is the `intra_chroma_pred_mode` that made the prediction, 0 for an inter one.
pub(super) fn quantise_chroma(
    source: &PcmSamples,
    prediction: &[[u8; 64]; 2],
    mode: u8,
    qp: i32,
    rounding: Rounding,
) -> Chroma {
    let planes = [&source.cb, &source.cr];
    let qp_c = chroma_qp(qp, CHROMA_QP_INDEX_OFFSET);
    let mut dc = [[0i32; 4]; 2];
    let mut ac = [[[0i32; 16]; 4]; 2];
    for c in 0..2 {
        let mut block_dc = [0i32; 4];
        for blk_idx in 0..4 {
            let coefficients =
                block_coefficients(planes[c], &prediction[c], 8, blk_idx % 2, blk_idx / 2);
            block_dc[blk_idx] = coefficients[0];
            ac[c][blk_idx] = ac_levels(&quantise(&coefficients, qp_c, rounding));
        }
        dc[c] = quantise_chroma_dc(&block_dc, qp_c, rounding);
    }
    let pattern = if ac.iter().flatten().flatten().any(|&l| l != 0) {
        2
    } else if dc.iter().flatten().any(|&l| l != 0) {
        1
    } else {
        0
    };
    Chroma {
        mode,
        pattern,
        dc,
        ac,
    }
}

/// Writes the chroma residual blocks of `chroma` (the end of `residual( )`, clause 7.3.5.3) and returns
/// the blocks as written, DC then AC, with the coefficient counts of the AC blocks.
pub(super) fn write_chroma_residual(
    w: &mut BitWriter,
    neighbours: &NcNeighbours,
    chroma: &Chroma,
) -> ([ResidualBlock; 2], [[ResidualBlock; 4]; 2], [[u8; 4]; 2]) {
    let mut dc_blocks = [ResidualBlock::EMPTY; 2];
    let mut ac_blocks = [[ResidualBlock::EMPTY; 4]; 2];
    let mut counts = [[0u8; 4]; 2];
    if chroma.pattern != 0 {
        for c in 0..2 {
            let mut dc = [0i32; 16];
            dc[..4].copy_from_slice(&chroma.dc[c]);
            dc_blocks[c] = write_residual_block(w, -1, 4, &dc);
        }
    }
    if chroma.pattern == 2 {
        for c in 0..2 {
            for blk_idx in 0..4 {
                let nc = neighbours.chroma(&counts[c], c, blk_idx % 2, blk_idx / 2);
                ac_blocks[c][blk_idx] = write_residual_block(w, nc, 15, &chroma.ac[c][blk_idx]);
                counts[c][blk_idx] = ac_blocks[c][blk_idx].total_coeff;
            }
        }
    }
    (dc_blocks, ac_blocks, counts)
}

/// The luma half of a macroblock tried as Intra4x4.
struct Intra4x4 {
    /// The prediction error of the 16 blocks plus the price of their mode bits.
    cost: u32,
    /// The mode syntax of each block by `blkIdx`.
    modes: [Intra4x4Mode; 16],
    /// The 16 quantised levels of each block by `blkIdx`, in scan order.
    levels: [[i32; 16]; 16],
}

/// Tries the macroblock at `addr` as Intra4x4: block by block in decoding order, chooses the mode with the
/// smallest prediction error plus mode bits, quantises the residual and reconstructs the block in
/// `builder`, because the next block predicts from it. The luma samples this leaves in `builder` are
/// provisional: the caller reconstructs the macroblock it finally writes.
fn try_intra_4x4(
    builder: &mut PictureBuilder,
    source: &PcmSamples,
    addr: usize,
    qp: i32,
) -> Intra4x4 {
    let lambda = bit_cost(qp);
    let mut cur = MbInfo::new(SLICE, true);
    let mut tried = Intra4x4 {
        cost: 0,
        modes: [Intra4x4Mode::Predicted; 16],
        levels: [[0; 16]; 16],
    };
    for blk_idx in 0..16 {
        let (bx, by) = luma_block_position(blk_idx);
        let block: [u8; 16] =
            std::array::from_fn(|i| source.luma[(by * 4 + i / 4) * 16 + bx * 4 + i % 4]);
        let predicted = builder.predicted_intra_4x4_mode(addr, blk_idx, &cur);
        let edge = builder.intra_edge_4x4(addr, SLICE, blk_idx);
        // prev_intra4x4_pred_mode_flag alone for the predicted mode, 3 bits of remainder more for another.
        let (cost, mode, prediction) = (0..9u8)
            .filter_map(|mode| {
                let prediction = predict_4x4(mode, &edge).ok()?;
                let bits = if mode == predicted { 1 } else { 4 };
                Some((sad(&prediction, &block) + lambda * bits, mode, prediction))
            })
            .min_by_key(|&(cost, mode, _)| (cost, mode))
            .expect("DC prediction needs no neighbour");
        tried.cost += cost;
        tried.modes[blk_idx] = match mode {
            m if m == predicted => Intra4x4Mode::Predicted,
            m if m < predicted => Intra4x4Mode::Remainder(m),
            m => Intra4x4Mode::Remainder(m - 1),
        };
        tried.levels[blk_idx] = quantise(
            &block_coefficients(&block, &prediction, 4, 0, 0),
            qp,
            Rounding::Intra,
        );
        builder
            .reconstruct_intra_4x4_block(
                addr,
                blk_idx,
                mode,
                Some(&tried.levels[blk_idx]),
                qp,
                &mut cur,
            )
            .expect("the chosen mode has its neighbours");
    }
    tried
}

/// How to code a macroblock as an intra macroblock: what [`choose_intra`] decides for [`write_intra`].
pub(super) struct IntraChoice {
    /// The luma prediction error, plus the price of the mode bits for Intra4x4.
    pub(super) cost: u32,
    luma: IntraLuma,
}

// Lives on the stack for one macroblock; a box would cost an allocation for each.
#[allow(clippy::large_enum_variant)]
enum IntraLuma {
    Intra4x4(Intra4x4),
    Intra16x16 {
        pred_mode: u8,
        prediction: [u8; 256],
    },
}

/// Chooses how to code the macroblock at `addr`, whose source samples are `source`, as an intra
/// macroblock at `qp`: Intra16x16 or (when `allow_4x4`) Intra4x4, by prediction error plus mode bits.
/// It leaves provisional luma samples of the macroblock in `builder`; whatever is written for the
/// macroblock reconstructs it afterwards.
pub(super) fn choose_intra(
    builder: &mut PictureBuilder,
    source: &PcmSamples,
    addr: usize,
    qp: i32,
    allow_4x4: bool,
) -> IntraChoice {
    // A mode whose neighbours are missing does not predict; DC always does.
    let luma_edge = builder.intra_edge_16x16(addr, SLICE);
    let (cost_16x16, pred_mode, prediction) = (0..4u8)
        .filter_map(|mode| {
            let prediction = predict_16x16(mode, &luma_edge).ok()?;
            Some((sad(&prediction, &source.luma), mode, prediction))
        })
        .min_by_key(|&(cost, mode, _)| (cost, mode))
        .expect("DC prediction needs no neighbour");
    match allow_4x4
        .then(|| try_intra_4x4(builder, source, addr, qp))
        .filter(|tried| tried.cost < cost_16x16)
    {
        Some(tried) => IntraChoice {
            cost: tried.cost,
            luma: IntraLuma::Intra4x4(tried),
        },
        None => IntraChoice {
            cost: cost_16x16,
            luma: IntraLuma::Intra16x16 {
                pred_mode,
                prediction,
            },
        },
    }
}

/// Writes the macroblock at `addr` to `w` as `choice` has it, with the chroma mode of the smallest
/// prediction error, and reconstructs it in `builder` from the very structure it wrote.
/// `mb_type_offset` is what the slice type adds to an intra `mb_type`: 0 in an I slice, 5 in a P slice
/// (Table 7-13).
pub(super) fn write_intra(
    w: &mut BitWriter,
    builder: &mut PictureBuilder,
    source: &PcmSamples,
    addr: usize,
    qp: i32,
    choice: &IntraChoice,
    mb_type_offset: u32,
) {
    let chroma = choose_chroma(builder, source, addr, qp);
    let (mb, luma_counts, chroma_counts) = match &choice.luma {
        IntraLuma::Intra4x4(tried) => {
            write_intra_4x4(w, builder, addr, tried, &chroma, mb_type_offset)
        }
        IntraLuma::Intra16x16 {
            pred_mode,
            prediction,
        } => write_intra_16x16(
            w,
            builder,
            source,
            addr,
            qp,
            *pred_mode,
            prediction,
            &chroma,
            mb_type_offset,
        ),
    };
    builder
        .coeff_counts()
        .record(addr, SLICE, luma_counts, chroma_counts);
    builder
        .reconstruct_intra(addr, SLICE, &mb, qp)
        .expect("the chosen modes have their neighbours");
}

/// Encodes the macroblock at `addr`, whose source samples are `source`, as an intra macroblock of an
/// I slice at `qp`: [`choose_intra`], then [`write_intra`].
pub(super) fn encode_intra(
    w: &mut BitWriter,
    builder: &mut PictureBuilder,
    source: &PcmSamples,
    addr: usize,
    qp: i32,
    allow_4x4: bool,
) {
    let choice = choose_intra(builder, source, addr, qp, allow_4x4);
    write_intra(w, builder, source, addr, qp, &choice, 0);
}

/// What a macroblock writer hands back: the macroblock as the reader will parse it, and the coefficient
/// counts of its luma blocks (raster order) and chroma AC blocks.
type Written = (IntraMacroblock, [u8; 16], [[u8; 4]; 2]);

/// Writes the macroblock at `addr` as Intra4x4 (`mb_type` 0, plus `mb_type_offset` in the stream) with
/// the modes and levels of `tried`.
fn write_intra_4x4(
    w: &mut BitWriter,
    builder: &mut PictureBuilder,
    addr: usize,
    tried: &Intra4x4,
    chroma: &Chroma,
    mb_type_offset: u32,
) -> Written {
    // Luma bit `b` covers the four blocks of 8x8 block `b`. A block of an 8x8 block that is not coded
    // holds no level, so leaving it out changes nothing.
    let luma_pattern = (0..4)
        .filter(|&b8| {
            tried.levels[b8 * 4..b8 * 4 + 4]
                .iter()
                .flatten()
                .any(|&level| level != 0)
        })
        .fold(0u8, |pattern, b8| pattern | 1 << b8);
    let mut mb = IntraMacroblock {
        mb_type: 0,
        prediction: IntraPrediction::Intra4x4 { modes: tried.modes },
        intra_chroma_pred_mode: chroma.mode,
        coded_block_pattern: chroma.pattern << 4 | luma_pattern,
        mb_qp_delta: 0,
        luma_dc: ResidualBlock::EMPTY,
        luma: [ResidualBlock::EMPTY; 16],
        chroma_dc: [ResidualBlock::EMPTY; 2],
        chroma_ac: [[ResidualBlock::EMPTY; 4]; 2],
    };
    w.put_ue(mb_type_offset + mb.mb_type);
    for mode in tried.modes {
        match mode {
            Intra4x4Mode::Predicted => w.put_bit(true),
            Intra4x4Mode::Remainder(remainder) => {
                w.put_bit(false);
                w.put_bits(u32::from(remainder), 3);
            }
        }
    }
    w.put_ue(u32::from(mb.intra_chroma_pred_mode));
    let code_num = INTRA_CODED_BLOCK_PATTERN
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
        mb.luma[blk_idx] = write_residual_block(w, nc, 16, &tried.levels[blk_idx]);
        luma_counts[by * 4 + bx] = mb.luma[blk_idx].total_coeff;
    }
    let chroma_counts;
    (mb.chroma_dc, mb.chroma_ac, chroma_counts) = write_chroma_residual(w, &neighbours, chroma);
    (mb, luma_counts, chroma_counts)
}

/// Writes the macroblock at `addr` as Intra16x16 with luma mode `pred_mode`, whose prediction is
/// `prediction`; `mb_type_offset` is added to its `mb_type` in the stream.
#[allow(clippy::too_many_arguments)]
fn write_intra_16x16(
    w: &mut BitWriter,
    builder: &mut PictureBuilder,
    source: &PcmSamples,
    addr: usize,
    qp: i32,
    pred_mode: u8,
    prediction: &[u8; 256],
    chroma: &Chroma,
    mb_type_offset: u32,
) -> Written {
    // Luma: the DC coefficients of the 16 blocks go through a transform of their own.
    let mut luma_dc = [0i32; 16];
    let mut luma_ac = [[0i32; 16]; 16];
    for (blk_idx, ac) in luma_ac.iter_mut().enumerate() {
        let (bx, by) = luma_block_position(blk_idx);
        let coefficients = block_coefficients(&source.luma, prediction, 16, bx, by);
        luma_dc[by * 4 + bx] = coefficients[0];
        *ac = ac_levels(&quantise(&coefficients, qp, Rounding::Intra));
    }
    let luma_dc = quantise_luma_dc(&luma_dc, qp);
    let luma_ac_coded = luma_ac.iter().flatten().any(|&level| level != 0);

    // Table 7-11: mb_type 1 to 24 are 4 prediction modes x 3 chroma patterns x 2 luma patterns.
    let mut mb = IntraMacroblock {
        mb_type: 1
            + u32::from(pred_mode)
            + 4 * u32::from(chroma.pattern)
            + if luma_ac_coded { 12 } else { 0 },
        prediction: IntraPrediction::Intra16x16 { pred_mode },
        intra_chroma_pred_mode: chroma.mode,
        coded_block_pattern: chroma.pattern << 4 | if luma_ac_coded { 15 } else { 0 },
        mb_qp_delta: 0,
        luma_dc: ResidualBlock::EMPTY,
        luma: [ResidualBlock::EMPTY; 16],
        chroma_dc: [ResidualBlock::EMPTY; 2],
        chroma_ac: [[ResidualBlock::EMPTY; 4]; 2],
    };
    w.put_ue(mb_type_offset + mb.mb_type);
    w.put_ue(u32::from(mb.intra_chroma_pred_mode));
    w.put_se(mb.mb_qp_delta);

    // residual( ) of clause 7.3.5.3. Every block the reconstruction reads is the block the writer
    // reports having written.
    let neighbours = builder.coeff_counts().neighbours(addr, SLICE);
    let mut luma_counts = [0u8; 16];
    mb.luma_dc = write_residual_block(w, neighbours.luma(&luma_counts, 0, 0), 16, &luma_dc);
    if luma_ac_coded {
        for blk_idx in 0..16 {
            let (bx, by) = luma_block_position(blk_idx);
            let nc = neighbours.luma(&luma_counts, bx, by);
            mb.luma[blk_idx] = write_residual_block(w, nc, 15, &luma_ac[blk_idx]);
            luma_counts[by * 4 + bx] = mb.luma[blk_idx].total_coeff;
        }
    }
    let chroma_counts;
    (mb.chroma_dc, mb.chroma_ac, chroma_counts) = write_chroma_residual(w, &neighbours, chroma);
    (mb, luma_counts, chroma_counts)
}
