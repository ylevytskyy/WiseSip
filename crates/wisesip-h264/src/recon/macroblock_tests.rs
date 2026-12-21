//! The per-macroblock interface driven without a bitstream: a macroblock built by hand from the syntax a
//! conformance stream carries must reconstruct to the samples JM produced for that macroblock.
//!
//! The syntax values were read once from the streams with the decoder's own parsers; the expected samples
//! come from JM (`predeblock.yuv`, `scripts/h264/build-jm.sh --predeblock`) and the conformance suite's
//! reference YUV, never from this crate.

use std::path::Path;

use super::*;
use crate::cavlc::ResidualBlock;
use crate::mb::intra::PcmSamples;

fn cached(stream: &str, file: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.cache/h264-conformance")
        .join(stream)
        .join(file);
    std::fs::read(&path).unwrap_or_else(|e| {
        panic!(
            "{}: {e}; run scripts/h264/fetch-conformance.sh and scripts/h264/build-jm.sh --predeblock",
            path.display()
        )
    })
}

/// Frame `n` of a raw I420 file of `width_mbs` x `height_mbs` macroblocks.
fn frame(yuv: &[u8], n: usize, width_mbs: usize, height_mbs: usize) -> Picture {
    let (w, h) = (width_mbs * 16, height_mbs * 16);
    let frame = &yuv[n * w * h * 3 / 2..(n + 1) * w * h * 3 / 2];
    Picture {
        width: w,
        height: h,
        y: frame[..w * h].to_vec(),
        cb: frame[w * h..w * h * 5 / 4].to_vec(),
        cr: frame[w * h * 5 / 4..].to_vec(),
    }
}

/// The `size` x `size` block of macroblock `(mx, my)` in a plane of `stride` samples per row.
fn block_of(plane: &[u8], stride: usize, mx: usize, my: usize, size: usize) -> Vec<u8> {
    (0..size)
        .flat_map(|y| {
            let at = (my * size + y) * stride + mx * size;
            plane[at..at + size].to_vec()
        })
        .collect()
}

/// Luma, Cb and Cr samples of macroblock `(mx, my)`.
fn macroblock_of(
    y: &[u8],
    cb: &[u8],
    cr: &[u8],
    width: usize,
    mx: usize,
    my: usize,
) -> [Vec<u8>; 3] {
    [
        block_of(y, width, mx, my, 16),
        block_of(cb, width / 2, mx, my, 8),
        block_of(cr, width / 2, mx, my, 8),
    ]
}

fn built(b: &PictureBuilder, mx: usize, my: usize) -> [Vec<u8>; 3] {
    macroblock_of(&b.y.data, &b.cb.data, &b.cr.data, b.y.stride, mx, my)
}

/// A residual block holding `levels` at its first scan positions.
fn levels(levels: &[i32]) -> ResidualBlock {
    let mut block = ResidualBlock::EMPTY;
    block.coeffs[..levels.len()].copy_from_slice(levels);
    block.total_coeff = levels.iter().filter(|&&l| l != 0).count() as u8;
    block
}

#[test]
fn a_hand_built_intra16x16_macroblock_reconstructs_to_the_samples_of_jm() {
    // BA1_FT_C, first picture, macroblock 295: the first of its slice, so it has no neighbour.
    // Intra_16x16 DC, chroma DC, QPY 32, luma DC and one AC level, chroma DC only.
    let (width_mbs, height_mbs, addr) = (22, 18, 295);
    let mut luma = [ResidualBlock::EMPTY; 16];
    luma[7] = levels(&[1]);
    let mb = IntraMacroblock {
        mb_type: 19,
        prediction: IntraPrediction::Intra16x16 { pred_mode: 2 },
        intra_chroma_pred_mode: 0,
        coded_block_pattern: 31,
        mb_qp_delta: 0,
        luma_dc: levels(&[4, 1, 2, -1, 1, -1, 1, -1, 0, 1]),
        luma,
        chroma_dc: [levels(&[-4]), levels(&[5])],
        chroma_ac: [[ResidualBlock::EMPTY; 4]; 2],
    };

    let mut builder = PictureBuilder::new(width_mbs, height_mbs, 0, false, &[]);
    builder.reconstruct_intra(addr, 0, &mb, 32).unwrap();

    let jm = frame(
        &cached("BA1_FT_C", "predeblock.yuv"),
        0,
        width_mbs,
        height_mbs,
    );
    let (mx, my) = (addr % width_mbs, addr / width_mbs);
    assert_eq!(
        built(&builder, mx, my),
        macroblock_of(&jm.y, &jm.cb, &jm.cr, jm.width, mx, my)
    );
}

#[test]
fn a_hand_built_p_l0_16x16_macroblock_reconstructs_to_the_samples_of_the_reference_decoder() {
    // NL2_Sony_H (loop filter off, one reference frame), picture 12, macroblock 0: P_L0_16x16 with
    // mvd (0, -1) against a zero predictor, so a quarter-sample vector that reaches above the picture;
    // three luma blocks carry one level each; QPY 28.
    let (width_mbs, height_mbs) = (11, 9);
    let yuv = cached("NL2_Sony_H", "NL2_Sony_H.yuv");
    let reference = frame(&yuv, 11, width_mbs, height_mbs);
    let expected = frame(&yuv, 12, width_mbs, height_mbs);

    let mut mvd = [[0, 0]; 16];
    mvd[0] = [0, -1];
    let mut luma = [ResidualBlock::EMPTY; 16];
    for block in &mut luma[5..8] {
        *block = levels(&[-1]);
    }
    let mb = InterMacroblock {
        mb_type: 0,
        sub_mb_type: [0; 4],
        ref_idx: [0; 4],
        mvd,
        mvd_count: 1,
        coded_block_pattern: 2,
        mb_qp_delta: 0,
        luma,
        chroma_dc: [ResidualBlock::EMPTY; 2],
        chroma_ac: [[ResidualBlock::EMPTY; 4]; 2],
    };

    let ref_lists = [vec![&reference]];
    let mut builder = PictureBuilder::new(width_mbs, height_mbs, 0, false, &ref_lists);
    builder
        .reconstruct_inter(0, 0, &mb, 28, &ref_lists[0])
        .unwrap();

    assert_eq!(
        built(&builder, 0, 0),
        macroblock_of(
            &expected.y,
            &expected.cb,
            &expected.cr,
            expected.width,
            0,
            0
        )
    );
    assert_ne!(
        built(&builder, 0, 0),
        macroblock_of(
            &reference.y,
            &reference.cb,
            &reference.cr,
            reference.width,
            0,
            0
        ),
        "the macroblock must differ from the co-located reference samples"
    );
}

#[test]
fn finish_returns_the_picture_and_the_loop_filter_inputs_of_every_macroblock() {
    let pcm = PcmSamples {
        luma: [77; 256],
        cb: [90; 64],
        cr: [100; 64],
    };
    let pcm_mb = IntraMacroblock {
        mb_type: 25,
        prediction: IntraPrediction::Pcm(Box::new(pcm)),
        intra_chroma_pred_mode: 0,
        coded_block_pattern: 0,
        mb_qp_delta: 0,
        luma_dc: ResidualBlock::EMPTY,
        luma: [ResidualBlock::EMPTY; 16],
        chroma_dc: [ResidualBlock::EMPTY; 2],
        chroma_ac: [[ResidualBlock::EMPTY; 4]; 2],
    };
    let reference = Picture {
        width: 32,
        height: 16,
        y: vec![200; 32 * 16],
        cb: vec![60; 16 * 8],
        cr: vec![70; 16 * 8],
    };
    let ref_lists = [vec![&reference]];

    let mut builder = PictureBuilder::new(2, 1, 0, false, &ref_lists);
    builder.reconstruct_intra(0, 0, &pcm_mb, 30).unwrap();
    assert!(builder.is_reconstructed(0));
    assert!(!builder.is_reconstructed(1));
    builder.reconstruct_pskip(1, 0, 30, &ref_lists[0]).unwrap();
    let done = builder.finish().unwrap();

    assert_eq!(done.picture.y[..16], [77; 16]);
    assert_eq!(done.picture.y[16..32], [200; 16]);
    // Clause 8.7.2: an I_PCM macroblock filters as if its QPY were 0.
    assert_eq!(done.macroblocks[0], MbEdgeInfo::intra(0, 0));
    assert!(!done.macroblocks[1].intra);
    assert_eq!(done.macroblocks[1].qp_y, 30);
}

#[test]
fn finish_refuses_a_picture_with_a_macroblock_that_was_never_reconstructed() {
    let builder = PictureBuilder::new(2, 1, 0, false, &[]);
    assert_eq!(
        builder.finish().unwrap_err(),
        ReconError::InvalidStream("the slices do not cover the picture")
    );
}

fn p_16x16(mvd: [i32; 2]) -> InterMacroblock {
    let mut all = [[0, 0]; 16];
    all[0] = mvd;
    InterMacroblock {
        mb_type: 0,
        sub_mb_type: [0; 4],
        ref_idx: [0; 4],
        mvd: all,
        mvd_count: 1,
        coded_block_pattern: 0,
        mb_qp_delta: 0,
        luma: [ResidualBlock::EMPTY; 16],
        chroma_dc: [ResidualBlock::EMPTY; 2],
        chroma_ac: [[ResidualBlock::EMPTY; 4]; 2],
    }
}

#[test]
fn the_predicted_vectors_are_the_median_of_the_left_above_and_above_left_macroblocks() {
    let reference = Picture {
        width: 32,
        height: 32,
        y: vec![100; 32 * 32],
        cb: vec![100; 16 * 16],
        cr: vec![100; 16 * 16],
    };
    let ref_lists = [vec![&reference]];
    let refs = &ref_lists[0];
    let mut builder = PictureBuilder::new(2, 2, 0, false, &ref_lists);

    // Nothing reconstructed: no neighbour, so both predictions are zero.
    assert_eq!(builder.predicted_pskip_mv(0, 0), [0, 0]);
    let cur = MbInfo::new(0, false);
    assert_eq!(builder.predicted_mv(0, (0, 0, 16, 16), 0, &cur), [0, 0]);

    // Worked by hand from clause 8.4.1.3:
    // macroblock 0: no neighbour, predictor (0, 0), mvd (4, 0) -> (4, 0);
    // macroblock 1: only the left one, predictor (4, 0), mvd (4, 8) -> (8, 8);
    // macroblock 2: above (4, 0) and above-right (8, 8), left missing counts as (0, 0):
    //               median (4, 0), mvd (-4, 4) -> (0, 4).
    builder
        .reconstruct_inter(0, 0, &p_16x16([4, 0]), 26, refs)
        .unwrap();
    builder
        .reconstruct_inter(1, 0, &p_16x16([4, 8]), 26, refs)
        .unwrap();
    builder
        .reconstruct_inter(2, 0, &p_16x16([-4, 4]), 26, refs)
        .unwrap();

    // Macroblock 3: left (0, 4), above (8, 8), above-right missing so above-left (4, 0): median (4, 4).
    assert_eq!(builder.predicted_mv(3, (0, 0, 16, 16), 0, &cur), [4, 4]);
    assert_eq!(builder.predicted_pskip_mv(3, 0), [4, 4]);
    // In another slice none of them is a neighbour.
    assert_eq!(builder.predicted_pskip_mv(3, 1), [0, 0]);

    builder.reconstruct_pskip(3, 0, 26, refs).unwrap();
    let done = builder.finish().unwrap();
    assert_eq!(done.macroblocks[2].mv, [[0, 4]; 16]);
    assert_eq!(done.macroblocks[3].mv, [[4, 4]; 16]);
}

#[test]
fn the_coefficient_count_context_averages_the_left_and_above_blocks() {
    let mut builder = PictureBuilder::new(2, 2, 0, false, &[]);
    let counts = builder.coeff_counts();
    let mut luma = [0u8; 16];
    luma[3] = 3; // right column, top row: left neighbour of block (0, 0) of macroblock 3
    luma[15] = 7;
    counts.record(2, 0, luma, [[0, 2, 0, 6], [0, 9, 0, 0]]);
    let mut luma = [0u8; 16];
    luma[12] = 6; // bottom row, left column: above neighbour of block (0, 0) of macroblock 3
    counts.record(1, 0, luma, [[0, 0, 5, 0], [0, 0, 1, 0]]);

    let none = [0u8; 16];
    let ctx = counts.neighbours(3, 0);
    // Clause 9.2.1: both available -> (nA + nB + 1) >> 1. A block of this macroblock not yet coded counts 0,
    // so 7 and 0 give 4, 4 and 0 give 2, 0 and 9 give 5, 6 and 0 give 3.
    assert_eq!(ctx.luma(&none, 0, 0), (3 + 6 + 1) >> 1);
    // Block (0, 3): the left macroblock's 7 and this macroblock's own block above it (0).
    assert_eq!(ctx.luma(&none, 0, 3), 4);
    assert_eq!(ctx.luma(&none, 1, 0), 0);
    // Inside the macroblock the counts of its own blocks decide.
    let mut own = [0u8; 16];
    own[0] = 4;
    own[5] = 9;
    assert_eq!(ctx.luma(&own, 1, 0), 2);
    assert_eq!(ctx.luma(&own, 1, 2), 5);
    assert_eq!(ctx.chroma(&[0; 4], 0, 0, 0), (2 + 5 + 1) >> 1);
    assert_eq!(ctx.chroma(&[0; 4], 1, 0, 0), (9 + 1 + 1) >> 1);
    assert_eq!(ctx.chroma(&[0; 4], 0, 0, 1), 3);
    // One available neighbour alone gives its count: macroblock 1 has only macroblock 0 to its left.
    let mut luma = [0u8; 16];
    luma[3] = 5;
    counts.record(0, 0, luma, [[0; 4]; 2]);
    assert_eq!(counts.neighbours(1, 0).luma(&none, 0, 0), 5);

    // A macroblock of another slice sees no neighbour; the first macroblock has none.
    assert_eq!(counts.neighbours(3, 1).luma(&none, 0, 0), 0);
    assert_eq!(counts.neighbours(0, 0).luma(&none, 0, 0), 0);
}
