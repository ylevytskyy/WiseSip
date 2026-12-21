//! M4, intra pictures: Intra16x16 macroblocks with the forward transform, the quantiser and the CAVLC
//! residual writer, through the one test seam (`oracle::encode_and_decode`).

mod common;

use std::collections::BTreeMap;

use wisesip_h264::cavlc::ResidualBlock;
use wisesip_h264::enc::Tools;
use wisesip_h264::{Encoder, EncoderConfig, Frame};

use common::oracle::{self, Run};

fn config(qp: u8) -> EncoderConfig {
    config_for(320, 240, qp)
}

fn config_for(width: u32, height: u32, qp: u8) -> EncoderConfig {
    EncoderConfig {
        width,
        height,
        fps: 15,
        bitrate_bps: 0,
        fixed_qp: Some(qp),
        keyframe_interval: 0,
        max_keyframe_bytes: 0,
    }
}

fn moving() -> Vec<Frame> {
    common::scene::moving(320, 240, 10)
}

/// Encodes `source` with Intra16x16 macroblocks alone, the subject of these tests; the four decodes are
/// identical or this panics.
fn encode_and_decode(config: EncoderConfig, source: &[Frame]) -> Run {
    oracle::encode_and_decode_with(
        Encoder::with_tools(config, Tools::Intra16x16Only).expect("the config is valid"),
        source,
    )
}

/// Encodes the 10 `moving` pictures at `qp`.
fn run_at(qp: u8, source: &[Frame]) -> Run {
    encode_and_decode(config(qp), source)
}

#[test]
fn ten_moving_pictures_at_qp_28_are_intra_16x16_pictures_that_all_four_decodes_agree_on() {
    let source = moving();
    let run = run_at(28, &source);
    assert_eq!(run.decoder.len(), 10);
    assert!(run.encoded.iter().all(|e| e.keyframe && e.qp == 28));

    let histogram = &run.histogram;
    assert_eq!(histogram.idr_pictures, 10);
    assert_eq!(
        histogram.nal_unit_types,
        BTreeMap::from([(5, 10), (7, 10), (8, 10)])
    );
    assert!(
        histogram.i_mb_types.keys().all(|t| (1..=24).contains(t)),
        "every macroblock is Intra16x16: {:?}",
        histogram.i_mb_types
    );
    assert_eq!(histogram.i_mb_types.values().sum::<usize>(), 10 * 300);
    assert_eq!(
        histogram.intra16x16_pred_modes.keys().collect::<Vec<_>>(),
        [&0, &1, &2, &3],
        "all four luma modes: {:?}",
        histogram.intra16x16_pred_modes
    );
    assert_eq!(
        histogram.chroma_pred_modes.keys().collect::<Vec<_>>(),
        [&0, &1, &2, &3],
        "all four chroma modes: {:?}",
        histogram.chroma_pred_modes
    );
    assert!(histogram.intra16x16_with_luma_ac > 0);
    assert!(histogram.intra16x16_without_luma_ac > 0);
    assert_eq!(
        histogram.chroma_patterns.keys().collect::<Vec<_>>(),
        [&0, &1, &2],
        "chroma without residual, with DC only, with AC: {:?}",
        histogram.chroma_patterns
    );
    assert!(histogram.escape_coded_levels > 0);

    // The plan's floors were 34 dB luma and 36 dB chroma; these are frozen from the first measurement
    // (37.24, 45.66, 45.68).
    let psnr = oracle::psnr(&source, &run.decoder);
    assert!(
        psnr[0] >= 37.2 && psnr[1] >= 45.6 && psnr[2] >= 45.6,
        "PSNR {psnr:?}"
    );
    // The stream is lossy and far smaller than the samples.
    let bytes: usize = run.encoded.iter().flat_map(|e| &e.nals).map(Vec::len).sum();
    assert!(psnr[0].is_finite());
    assert!(bytes < 10 * 320 * 240 * 3 / 2 / 4, "{bytes} bytes");
}

#[test]
fn quality_falls_as_qp_rises_from_10_through_28_to_51() {
    let source = moving();
    let psnr = [10, 28, 51].map(|qp| oracle::psnr(&source, &run_at(qp, &source).decoder));
    for plane in 0..3 {
        assert!(
            psnr[0][plane] > psnr[1][plane] && psnr[1][plane] > psnr[2][plane],
            "plane {plane}: {psnr:?}"
        );
    }
    // The plan's floor at QP 10 was 44 dB; frozen from the first measurement (51.22).
    assert!(psnr[0][0] >= 51.0, "luma at QP 10: {psnr:?}");
    // At QP 51 the chroma QP is 39 (Table 8-15), so chroma stays far better than luma (23.12, 38.14 and
    // 37.79 measured).
    assert!(
        psnr[2][0] >= 23.0 && psnr[2][1] >= 38.0 && psnr[2][2] >= 37.7,
        "at QP 51: {psnr:?}"
    );
}

#[test]
fn the_histogram_counts_a_level_as_escape_coded_by_its_size_and_what_was_coded_before_it() {
    let block = |coeffs: &[i32], trailing_ones: u8| {
        let mut b = ResidualBlock::EMPTY;
        b.coeffs[..coeffs.len()].copy_from_slice(coeffs);
        b.total_coeff = coeffs.iter().filter(|&&c| c != 0).count() as u8;
        b.trailing_ones = trailing_ones;
        b
    };
    // Coded first, with suffixLength 0 and no trailing one: the codes 0 to 29 serve the levels up to
    // 16 and down to -16.
    assert_eq!(oracle::escape_coded_levels(&block(&[16], 0)), 0);
    assert_eq!(oracle::escape_coded_levels(&block(&[-16], 0)), 0);
    assert_eq!(oracle::escape_coded_levels(&block(&[17], 0)), 1);
    assert_eq!(oracle::escape_coded_levels(&block(&[-17], 0)), 1);
    // After three trailing ones the first level has no offset: 15 is the last without the escape.
    assert_eq!(oracle::escape_coded_levels(&block(&[15, 1, 1, 1], 3)), 0);
    assert_eq!(oracle::escape_coded_levels(&block(&[16, 1, 1, 1], 3)), 1);
    // After a level of 4 (coded first), suffixLength is 2: the codes below 60 serve up to 30.
    assert_eq!(oracle::escape_coded_levels(&block(&[30, 4], 0)), 0);
    assert_eq!(oracle::escape_coded_levels(&block(&[31, 4], 0)), 1);
    assert_eq!(
        oracle::escape_coded_levels(&block(&[2063, 2063, 2063], 0)),
        3
    );
    assert_eq!(oracle::escape_coded_levels(&ResidualBlock::EMPTY), 0);
}

/// A picture with every sample of a plane given by `(x, y)`.
fn picture(
    width: u32,
    height: u32,
    luma: impl Fn(u32, u32) -> u8,
    cb: impl Fn(u32, u32) -> u8,
    cr: impl Fn(u32, u32) -> u8,
) -> Frame {
    let plane = |w: u32, h: u32, f: &dyn Fn(u32, u32) -> u8| -> Vec<u8> {
        (0..h).flat_map(|y| (0..w).map(move |x| f(x, y))).collect()
    };
    Frame {
        width,
        height,
        poc: 0,
        y: plane(width, height, &luma),
        u: plane(width / 2, height / 2, &cb),
        v: plane(width / 2, height / 2, &cr),
    }
}

/// 100 and 156 in turn: a texture whose mean is 128.
fn checkerboard(x: u32, y: u32) -> u8 {
    if (x + y).is_multiple_of(2) { 100 } else { 156 }
}

#[test]
fn texture_in_the_first_luma_block_alone_is_coded_as_luma_ac() {
    // One macroblock, predicted as 128 everywhere: only block 0 has a residual, and its mean is 0.
    let source = [picture(
        16,
        16,
        |x, y| {
            if x < 4 && y < 4 {
                checkerboard(x, y)
            } else {
                128
            }
        },
        |_, _| 128,
        |_, _| 128,
    )];
    let run = encode_and_decode(config_for(16, 16, 10), &source);
    assert_eq!(run.histogram.intra16x16_with_luma_ac, 1);
    let psnr = oracle::psnr(&source, &run.decoder);
    assert!(psnr[0] >= 45.0, "PSNR {psnr:?}");
}

#[test]
fn texture_in_cr_alone_is_coded_as_chroma_ac() {
    let source = [picture(16, 16, |_, _| 128, |_, _| 128, checkerboard)];
    let run = encode_and_decode(config_for(16, 16, 10), &source);
    assert_eq!(run.histogram.chroma_patterns, BTreeMap::from([(2, 1)]));
    let psnr = oracle::psnr(&source, &run.decoder);
    assert!(psnr[2] >= 45.0, "PSNR {psnr:?}");
}

#[test]
fn the_chroma_mode_follows_cr_when_cb_is_flat() {
    // Cr is constant along every row and differs between rows; Cb is flat, so every mode predicts it
    // exactly. The second macroblock has a left neighbour only: horizontal prediction fits Cr, DC does
    // not. The first has no neighbour and takes DC.
    let source = [picture(
        32,
        16,
        |_, _| 128,
        |_, _| 128,
        |_, y| (60 + 20 * y) as u8,
    )];
    let run = encode_and_decode(config_for(32, 16, 10), &source);
    assert_eq!(
        run.histogram.chroma_pred_modes,
        BTreeMap::from([(0, 1), (1, 1)])
    );
}

#[test]
fn pictures_of_blocks_with_mixed_amounts_of_noise_are_decoded_alike_by_all_four_decodes() {
    // Every 4x4 block draws its own noise amplitude, so neighbouring blocks hold very different numbers
    // of coefficients and each block's coefficient-count context depends on which neighbour is read.
    let mut seed: u32 = 0x00C0_FFEE;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    let mut noisy_plane = |width: u32, height: u32| -> Vec<u8> {
        let amplitudes: Vec<u32> = (0..width / 4 * (height / 4))
            .map(|_| [0, 0, 4, 16, 64, 255][(next() % 6) as usize])
            .collect();
        (0..width * height)
            .map(|i| {
                let amplitude = amplitudes[(i / width / 4 * (width / 4) + i % width / 4) as usize];
                (128 - amplitude / 2 + next() % (amplitude + 1)).min(255) as u8
            })
            .collect()
    };
    for qp in [10, 16, 22, 28, 34, 40] {
        let source: Vec<Frame> = (0..3)
            .map(|_| Frame {
                width: 64,
                height: 48,
                poc: 0,
                y: noisy_plane(64, 48),
                u: noisy_plane(32, 24),
                v: noisy_plane(32, 24),
            })
            .collect();
        let run = encode_and_decode(config_for(64, 48, qp), &source);
        assert_eq!(run.decoder.len(), 3, "QP {qp}");
        assert!(run.histogram.chroma_patterns.contains_key(&2), "QP {qp}");
    }
}
