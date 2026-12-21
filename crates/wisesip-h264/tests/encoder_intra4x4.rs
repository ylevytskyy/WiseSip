//! M4, Intra4x4: intra macroblocks may be Intra4x4 (nine modes per block) as well as Intra16x16, through
//! the one test seam (`oracle::encode_and_decode`).

mod common;

use std::collections::BTreeMap;

use wisesip_h264::enc::Tools;
use wisesip_h264::mb::intra::Intra4x4Mode;
use wisesip_h264::{Encoder, EncoderConfig, Frame};

use common::oracle::{self, Intra4x4ModeMap, Run};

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

/// The four decodes of `source` encoded with the intra tools alone: every picture an IDR picture.
fn all_idr(config: EncoderConfig, source: &[Frame]) -> Run {
    oracle::encode_and_decode_with(
        Encoder::with_tools(config, Tools::IntraOnly).expect("the config is valid"),
        source,
    )
}

/// The bytes of all NAL units of a run.
fn stream_bytes(run: &Run) -> usize {
    run.encoded.iter().flat_map(|e| &e.nals).map(Vec::len).sum()
}

#[test]
fn ten_moving_pictures_at_qp_28_use_every_intra_4x4_mode_beside_intra_16x16_macroblocks() {
    let source = moving();
    let run = all_idr(config_for(320, 240, 28), &source);
    assert_eq!(run.decoder.len(), 10);

    let histogram = &run.histogram;
    assert_eq!(histogram.idr_pictures, 10);
    assert_eq!(
        histogram.intra4x4_pred_modes.keys().collect::<Vec<_>>(),
        [&0, &1, &2, &3, &4, &5, &6, &7, &8],
        "all nine Intra4x4 modes: {:?}",
        histogram.intra4x4_pred_modes
    );
    assert!(histogram.intra4x4_modes_predicted > 0);
    assert!(histogram.intra4x4_modes_not_predicted > 0);
    assert_eq!(
        histogram
            .intra4x4_top_right_substituted
            .keys()
            .collect::<Vec<_>>(),
        [&3, &7],
        "both modes that read the top-right samples, without a top-right neighbour"
    );
    assert_eq!(
        histogram.pictures_with_intra4x4_and_intra16x16, 10,
        "every picture mixes the two: {:?}",
        histogram.i_mb_types
    );
    assert!(
        histogram.i_mb_types.keys().all(|t| (0..=24).contains(t)),
        "no I_PCM: {:?}",
        histogram.i_mb_types
    );
}

/// Luma PSNR and stream size of a run.
fn luma_and_bytes(source: &[Frame], run: &Run) -> (f64, usize) {
    (oracle::psnr(source, &run.decoder)[0], stream_bytes(run))
}

// The plan asked for a smaller stream "with luma PSNR no lower" at the same QP. On the `moving` scene
// that does not hold at QP 28: 95,544 bytes at 36.80 dB with Intra4x4 against 118,970 bytes at 37.24 dB
// without (the cause is not established; on camera video it holds, see the test further down). What
// holds here is that Intra4x4 one QP step finer beats Intra16x16 alone on both counts (102,204 bytes at
// 37.38 dB at QP 27).
#[test]
fn intra_4x4_one_qp_step_finer_is_smaller_than_intra_16x16_alone_with_luma_quality_no_lower() {
    let source = moving();
    let intra16x16 = oracle::encode_and_decode_with(
        Encoder::with_tools(config_for(320, 240, 28), Tools::Intra16x16Only)
            .expect("the config is valid"),
        &source,
    );
    assert_eq!(
        intra16x16.histogram.intra4x4_pred_modes,
        BTreeMap::new(),
        "the stream to compare against has no Intra4x4 macroblock"
    );
    let (luma_16x16, bytes_16x16) = luma_and_bytes(&source, &intra16x16);

    let finer = all_idr(config_for(320, 240, 27), &source);
    let (luma, bytes) = luma_and_bytes(&source, &finer);
    assert!(
        bytes < bytes_16x16 && luma >= luma_16x16,
        "{bytes} bytes at {luma} dB with Intra4x4 at QP 27, {bytes_16x16} bytes at {luma_16x16} dB \
         without at QP 28"
    );
}

#[test]
fn at_the_same_qp_intra_4x4_saves_a_sixth_of_the_stream_for_under_half_a_decibel_of_luma() {
    let source = moving();
    let config = config_for(320, 240, 28);
    let intra16x16 = oracle::encode_and_decode_with(
        Encoder::with_tools(config.clone(), Tools::Intra16x16Only).expect("the config is valid"),
        &source,
    );
    let (luma_16x16, bytes_16x16) = luma_and_bytes(&source, &intra16x16);
    let (luma, bytes) = luma_and_bytes(&source, &all_idr(config, &source));
    // Measured: 95,544 bytes against 118,970 (a fifth smaller), 36.80 dB against 37.24 dB.
    assert!(
        bytes * 6 <= bytes_16x16 * 5 && luma >= luma_16x16 - 0.5,
        "{bytes} bytes at {luma} dB with Intra4x4, {bytes_16x16} bytes at {luma_16x16} dB without"
    );
}

/// The first `frames` pictures (176x144) of the conformance stream BA1_Sony_D's reference output: camera
/// video, unlike the generated scenes.
fn camera_pictures(frames: usize) -> Vec<Frame> {
    let path = common::cache_dir().join("BA1_Sony_D/BA1_Sony_D.yuv");
    let bytes = std::fs::read(&path).unwrap_or_else(|e| {
        panic!(
            "cannot read {} (fetch it with scripts/h264/fetch-conformance.sh): {e}",
            path.display()
        )
    });
    let mut pictures = oracle::split_i420(&bytes, 176, 144).expect("whole pictures");
    assert!(pictures.len() >= frames);
    pictures.truncate(frames);
    pictures
}

// The plan's criterion as written. It holds on camera video; on the `moving` scene it does not (above).
#[test]
fn on_camera_video_intra_4x4_is_smaller_at_the_same_qp_with_luma_quality_no_lower() {
    let source = camera_pictures(5);
    for qp in [22, 28, 34] {
        let config = config_for(176, 144, qp);
        let intra16x16 = oracle::encode_and_decode_with(
            Encoder::with_tools(config.clone(), Tools::Intra16x16Only)
                .expect("the config is valid"),
            &source,
        );
        let (luma_16x16, bytes_16x16) = luma_and_bytes(&source, &intra16x16);
        let (luma, bytes) = luma_and_bytes(&source, &all_idr(config, &source));
        assert!(
            bytes < bytes_16x16 && luma >= luma_16x16,
            "QP {qp}: {bytes} bytes at {luma} dB with Intra4x4, {bytes_16x16} bytes at \
             {luma_16x16} dB without"
        );
    }
}

/// A picture with every sample of the luma plane given by `(x, y)` and flat chroma.
fn luma_picture(width: u32, height: u32, luma: impl Fn(u32, u32) -> u8) -> Frame {
    Frame {
        width,
        height,
        poc: 0,
        y: (0..height)
            .flat_map(|y| (0..width).map(|x| luma(x, y)).collect::<Vec<_>>())
            .collect(),
        u: vec![128; (width * height / 4) as usize],
        v: vec![128; (width * height / 4) as usize],
    }
}

#[test]
fn rows_of_different_brightness_in_one_quarter_of_a_macroblock_are_coded_in_that_quarter_alone() {
    // One macroblock, flat but for its bottom-right quarter, whose rows differ and are constant along x.
    // Predicted as one 16x16 block the whole quarter is residual. As 4x4 blocks, the two right blocks of
    // the quarter repeat the left ones by horizontal prediction, so Intra4x4 is cheaper; only the fourth
    // 8x8 block holds coefficients. The bottom-left block of the quarter is horizontal too: the flat 128
    // to its left is nearer its rows (120 to 180) than the mean of that and the 100 above it.
    let source = [luma_picture(16, 16, |x, y| {
        if x >= 8 && y >= 8 {
            (40 + 20 * (y - 8)) as u8
        } else {
            128
        }
    })];
    let run = all_idr(config_for(16, 16, 10), &source);
    let histogram = &run.histogram;
    assert_eq!(histogram.i_mb_types, BTreeMap::from([(0, 1)]));
    assert_eq!(
        histogram.intra4x4_coded_block_patterns,
        BTreeMap::from([(8, 1)])
    );
    // Blocks 3, 7, 11, 13 and 15 have no top-right neighbour, but no block here uses a mode that reads
    // one; and one macroblock is not a mix of two kinds.
    assert_eq!(histogram.intra4x4_top_right_substituted, BTreeMap::new());
    // The quarter's top-left block is DC as predicted; its other three are horizontal, the first two
    // of them against a DC prediction and the last with horizontal to its left and above.
    assert_eq!(
        (
            histogram.intra4x4_modes_predicted,
            histogram.intra4x4_modes_not_predicted
        ),
        (14, 2)
    );
    assert_eq!(histogram.pictures_with_intra4x4_and_intra16x16, 0);
    assert_eq!(
        histogram.intra4x4_pred_modes,
        BTreeMap::from([(1, 3), (2, 13)])
    );
    let psnr = oracle::psnr(&source, &run.decoder);
    assert!(psnr[0] >= 45.0, "PSNR {psnr:?}");
}

#[test]
fn at_qp_40_intra_4x4_macroblocks_without_luma_residual_decode_alike_four_ways() {
    // A macroblock without any residual sends no `mb_qp_delta`; one with chroma residual alone does.
    let source = common::scene::moving(320, 240, 3);
    let run = all_idr(config_for(320, 240, 40), &source);
    let patterns = &run.histogram.intra4x4_coded_block_patterns;
    assert!(
        patterns.contains_key(&0),
        "no residual at all: {patterns:?}"
    );
    assert!(
        patterns.contains_key(&16) || patterns.contains_key(&32),
        "chroma residual alone: {patterns:?}"
    );
}

#[test]
fn a_flat_picture_stays_intra_16x16() {
    // Mid-grey is what DC prediction gives without neighbours, so every prediction is exact and the
    // mode bits of sixteen blocks are all that tells the two apart.
    let source = [luma_picture(32, 32, |_, _| 128)];
    let run = all_idr(config_for(32, 32, 28), &source);
    assert!(
        !run.histogram.i_mb_types.contains_key(&0),
        "{:?}",
        run.histogram.i_mb_types
    );
}

#[test]
fn the_histogram_derives_an_intra_4x4_mode_from_the_modes_to_the_left_of_and_above_the_block() {
    use Intra4x4Mode::{Predicted, Remainder};
    // A picture of 2 x 2 macroblocks. Macroblock 0 has no neighbour: a block of its top row or left
    // column is predicted DC (2) whatever its one neighbour holds.
    let mut map = Intra4x4ModeMap::new(2, 2);
    let mut syntax = [Predicted; 16];
    syntax[0] = Remainder(0); // below the prediction 2: mode 0
    syntax[1] = Remainder(2); // not below it: mode 3
    syntax[2] = Remainder(7); // mode 8
    syntax[3] = Predicted; // left 8, above 3: mode 3
    syntax[5] = Remainder(5); // top row, right column: mode 6
    syntax[10] = Remainder(1); // left column, bottom row: mode 1
    syntax[6] = Remainder(3); // left 3 (block 3), above 2 (block 4): predicted 2, mode 4
    let modes = map.derive(0, &syntax);
    assert_eq!(modes[..7], [0, 3, 8, 3, 2, 6, 4]);
    assert_eq!(modes[10], 1);

    // Macroblock 1 is not Intra4x4 and reads as DC.
    map.record_other(1);
    // Macroblock 0's bottom row then derives as 1, 1, 1, 1 (block 10 is 1; block 11 has it to the left
    // and DC above; blocks 14 and 15 inherit it as the smaller neighbour).
    assert_eq!([modes[10], modes[11], modes[14], modes[15]], [1, 1, 1, 1]);
    // Macroblock 2 is below macroblock 0: its block 0 has no left neighbour (DC); every other block of
    // it has a 1 to the left or above and is sent as predicted.
    let mut below = [Predicted; 16];
    below[0] = Remainder(4); // mode 5
    let modes = map.derive(2, &below);
    assert_eq!(modes[0], 5);
    assert_eq!(modes[1], 1, "min of 5 to the left and 1 above");
    assert_eq!([modes[5], modes[7]], [1, 1], "its right column");
    // Macroblock 3: left is macroblock 2 (right column 1), above is macroblock 1 (DC).
    let mut last = [Predicted; 16];
    last[0] = Remainder(2); // predicted min(1, 2) = 1, not below it: mode 3
    last[2] = Remainder(1); // left 1, above block 0's 3: predicted 1, mode 2
    let modes = map.derive(3, &last);
    assert_eq!(modes[0], 3);
    assert_eq!(modes[1], 2, "left 3, above DC of an Intra16x16 macroblock");
    assert_eq!(modes[2], 2);
}

#[test]
fn the_histogram_reads_the_block_beside_each_block_in_the_macroblocks_to_the_left_and_above() {
    use Intra4x4Mode::{Predicted, Remainder};
    // Macroblock 0 of a 2 x 2 picture: DC everywhere but its right column (8, 6, 4, 7 from the top) and
    // its bottom row (0, 3, 5, 7 from the left), so a neighbour read at the wrong place shows.
    let mut map = Intra4x4ModeMap::new(2, 2);
    let mut syntax = [Predicted; 16];
    syntax[5] = Remainder(7); // predicted 2: mode 8
    syntax[7] = Remainder(5); // left 2, above 8: mode 6
    syntax[13] = Remainder(3); // left 2, above 6: mode 4
    syntax[10] = Remainder(0); // predicted 2: mode 0
    syntax[11] = Remainder(2); // left 0, above 2: predicted 0, mode 3
    syntax[14] = Remainder(4); // left 3, above 2: predicted 2, mode 5
    syntax[15] = Remainder(6); // left 5, above 4: predicted 4, mode 7
    let modes = map.derive(0, &syntax);
    assert_eq!([modes[5], modes[7], modes[13], modes[15]], [8, 6, 4, 7]);
    assert_eq!([modes[10], modes[11], modes[14], modes[15]], [0, 3, 5, 7]);

    // Macroblock 1, to the right: its left column takes the smaller of the block to the left and the
    // block above.
    let mut right = [Predicted; 16];
    right[0] = Remainder(7); // nothing above: predicted 2, mode 8
    let modes = map.derive(1, &right);
    assert_eq!(
        [modes[0], modes[2], modes[8], modes[10]],
        [8, 6, 4, 4],
        "left 8, 6, 4, 7 against the block above"
    );

    // Macroblock 2, below: its top row.
    let mut below = [Predicted; 16];
    below[0] = Remainder(7); // nothing to the left: predicted 2, mode 8
    below[1] = Remainder(7); // left 8, above 3: predicted 3, mode 8
    below[4] = Remainder(7); // left 8, above 5: predicted 5, mode 8
    let modes = map.derive(2, &below);
    assert_eq!(
        [modes[0], modes[1], modes[4], modes[5]],
        [8, 8, 8, 7],
        "the last one: left 8, above 7"
    );
}

#[test]
fn the_histogram_knows_which_blocks_have_samples_above_and_to_the_right() {
    // 3 macroblocks wide. In the top row no block of a macroblock's top row has anything above.
    for blk_idx in [0, 1, 4, 5] {
        assert!(!oracle::top_right_available(3, 1, blk_idx), "{blk_idx}");
    }
    // Below the top row they do, apart from block 5 of the last macroblock of a row, whose top-right
    // neighbour would be outside the picture.
    for blk_idx in [0, 1, 4, 5] {
        assert!(oracle::top_right_available(3, 4, blk_idx), "{blk_idx}");
    }
    assert!(oracle::top_right_available(3, 5, 4));
    assert!(!oracle::top_right_available(3, 5, 5));
    // Inside a macroblock: the block above and to the right is decoded later, or belongs to the
    // macroblock to the right, for blocks 3, 7, 11, 13 and 15.
    let inside: Vec<usize> = (0..16)
        .filter(|&blk_idx| !oracle::top_right_available(3, 4, blk_idx))
        .collect();
    assert_eq!(inside, [3, 7, 11, 13, 15]);
}
