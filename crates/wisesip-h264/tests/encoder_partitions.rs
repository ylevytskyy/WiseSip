//! M4, inter partitions: a P macroblock may be cut into 16x8, 8x16 or 8x8 partitions, and an 8x8 block
//! into 8x4, 4x8 or 4x4 sub-partitions, each with its own vector, through the one test seam
//! (`oracle::encode_and_decode`).

mod common;

use std::collections::BTreeMap;

use wisesip_h264::enc::Tools;
use wisesip_h264::{EncodedFrame, Encoder, EncoderConfig};

use common::oracle::{self, MotionMap, PartitionVector, Predictor};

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

fn stream_bytes(encoded: &[EncodedFrame]) -> usize {
    encoded.iter().flat_map(|e| &e.nals).map(Vec::len).sum()
}

/// The vectors and predictor kinds of `partitions`, in order.
fn vectors(partitions: &[PartitionVector]) -> Vec<([i32; 2], Predictor)> {
    partitions.iter().map(|p| (p.mv, p.predictor)).collect()
}

/// The six macroblocks of the hand-worked 3 x 2 picture, as `(mb_type, sub_mb_type, mvds)`. The
/// comments of the test below work every vector out.
#[allow(clippy::type_complexity)]
fn hand_macroblocks() -> [(u32, [u32; 4], Vec<[i32; 2]>); 6] {
    [
        (1, [0; 4], vec![[4, 0], [0, 8]]),
        (2, [0; 4], vec![[-8, 0], [0, 4]]),
        (
            3,
            [0, 1, 2, 3],
            vec![
                [4, -4],
                [8, 0],
                [0, 8],
                [-4, 0],
                [0, -4],
                [4, 0],
                [0, 0],
                [-4, -8],
                [0, -8],
            ],
        ),
        (0, [0; 4], vec![[8, 8]]),
        (1, [0; 4], vec![[0, 0], [-8, 0]]),
        (2, [0; 4], vec![[0, 0], [4, -1024]]),
    ]
}

#[test]
fn the_histogram_derives_the_vector_of_every_partition_shape_from_its_own_neighbours() {
    use Predictor::*;
    let mut map = MotionMap::new(3, 2);
    let mbs = hand_macroblocks();
    let mut inter = |addr: usize| {
        let (mb_type, sub, mvds) = &mbs[addr];
        vectors(&map.inter(addr, *mb_type, sub.map(|s| s as u8), mvds))
    };

    // Macroblock 0, two 16x8. The upper one has no neighbour: the median of nothing, (0, 0). The lower
    // one has nothing to its left, so it is not directional; above it is the upper one, (4, 0), and
    // nothing above-right or above-left: the only inter neighbour.
    assert_eq!(inter(0), [([4, 0], Median), ([4, 8], Above)]);
    // Macroblock 1, two 8x16. The left one takes the vector to its left, (4, 0). The right one has
    // nothing above-right or above-left, so it is not directional; with nothing above at all the left
    // neighbour, the left partition's (-4, 0), stands for all three.
    assert_eq!(inter(1), [([-4, 0], Directional8x16), ([-4, 4], Left)]);
    // Macroblock 2, P_8x8, the last of the top row.
    assert_eq!(
        inter(2),
        [
            // 8x8: left (-4, 4) and nothing above.
            ([0, 0], Left),
            // Upper 8x4: left (0, 0) and nothing above.
            ([8, 0], Left),
            // Lower 8x4: left (0, 0); above (8, 0); above-right is outside the picture, so above-left
            // (0, 0). The median is (0, 0).
            ([0, 8], Median),
            // Left 4x8: left (-4, 4) in macroblock 1; above and above-right (0, 0), the 8x8. Median
            // (0, 0).
            ([-4, 0], Median),
            // Right 4x8: left (-4, 0); above (0, 0); above-right the lower 8x4, (0, 8). Median (0, 0).
            ([0, -4], Median),
            // First 4x4: left (0, -4); above and above-right the lower 8x4, (0, 8). Median (0, 8).
            ([4, 8], Median),
            // Second 4x4: left (4, 8); above (0, 8); above-right is outside the picture, so above-left
            // (0, 8). Median (0, 8).
            ([0, 8], Median),
            // Third 4x4: left (0, -4); above (4, 8); above-right (0, 8), the second 4x4. Median (0, 8).
            ([-4, 0], Median),
            // Fourth 4x4: left (-4, 0); above (0, 8); above-right is not there, so above-left (4, 8).
            // Median (0, 8).
            ([0, 0], Median),
        ]
    );
    // Macroblock 3, 16x16, the first of the bottom row: nothing to the left; above (4, 8), the lower
    // half of macroblock 0; above-right (-4, 0), the left half of macroblock 1. Median (0, 0).
    assert_eq!(inter(3), [([8, 8], Median)]);
    // Macroblock 4, two 16x8. The upper one takes the vector above it, (-4, 0). The lower one takes
    // the vector to its left, (8, 8).
    assert_eq!(
        inter(4),
        [([-4, 0], Directional16x8), ([0, 8], Directional16x8)]
    );
    // Macroblock 5, two 8x16, the last of its row. The left one takes the vector to its left, (-4, 0).
    // The right one has nothing above-right, so above-left stands in: the right 4x8 of macroblock 2,
    // (0, -4). Its vector is a quarter sample beyond the 256 samples up of level 3.
    assert_eq!(
        inter(5),
        [([-4, 0], Directional8x16), ([4, -1028], Directional8x16)]
    );
}

#[test]
fn the_histogram_takes_the_vector_above_right_when_it_is_the_only_inter_neighbour() {
    let mut map = MotionMap::new(3, 2);
    map.intra(0);
    // Macroblock 1: an intra macroblock to the left and nothing above: (0, 0).
    assert_eq!(map.inter_16x16(1, [8, -4]), [8, -4]);
    map.intra(2);
    // Macroblock 3: nothing to the left, intra above, (8, -4) above-right.
    assert_eq!(
        vectors(&map.inter(3, 0, [0; 4], &[[1, 1]])),
        [([9, -3], Predictor::AboveRight)]
    );
    // Macroblock 4, two 16x8: the upper one has (8, -4) above. The lower one has (9, -3) to its left.
    assert_eq!(
        vectors(&map.inter(4, 1, [0; 4], &[[0, 0], [0, 0]])),
        [
            ([8, -4], Predictor::Directional16x8),
            ([9, -3], Predictor::Directional16x8)
        ]
    );
}

#[test]
fn the_histogram_does_not_look_at_a_block_of_the_same_macroblock_that_comes_later() {
    let mut map = MotionMap::new(2, 1);
    // P_8x8: four 4x4 in the first 8x8 block, then three 8x8.
    let mvds = [[4, 0], [0, 4], [-4, 8], [0, 0], [0, 0], [0, 0], [0, 0]];
    assert_eq!(
        vectors(&map.inter(0, 3, [3, 0, 0, 0], &mvds)),
        [
            // First 4x4: no neighbour.
            ([4, 0], Predictor::Median),
            // Second: left (4, 0), nothing above.
            ([4, 4], Predictor::Left),
            // Third: nothing to the left; above (4, 0); above-right (4, 4). Median (4, 0).
            ([0, 8], Predictor::Median),
            // Fourth: left (0, 8); above (4, 4); above-right is the second 8x8 block, which comes
            // later, so above-left (4, 0) stands in. Median (4, 4).
            ([4, 4], Predictor::Median),
            // Second 8x8: left (4, 4), nothing above.
            ([4, 4], Predictor::Left),
            // Third 8x8: nothing to the left; above (0, 8); above-right (4, 4). Median (0, 4).
            ([0, 4], Predictor::Median),
            // Fourth 8x8: left (0, 4); above (4, 4); above-right is the next macroblock, so
            // above-left, the fourth 4x4, (4, 4). Median (4, 4).
            ([4, 4], Predictor::Median),
        ]
    );
}

#[test]
fn the_histogram_counts_the_partitions_of_a_hand_written_p_slice() {
    let histogram = oracle::hand_p_histogram(|w| {
        for (mb_type, sub, mvds) in hand_macroblocks() {
            w.ue(0); // mb_skip_run
            if mb_type == 0 {
                oracle::hand_p_16x16(w, mvds[0]);
            } else {
                oracle::hand_p_partitions(w, mb_type, sub, &mvds);
            }
        }
    });
    assert_eq!(
        histogram,
        oracle::Histogram {
            nal_unit_types: BTreeMap::from([(1, 1), (7, 1), (8, 1)]),
            p_pictures: 1,
            p_mb_types: BTreeMap::from([(0, 1), (1, 2), (2, 2), (3, 1)]),
            // Macroblock 3 alone is 16x16: (8, 8) takes it two samples below the picture.
            p_16x16_with_vector_difference: 1,
            p_16x16_vectors_outside_picture: 1,
            p_inter_coded_block_patterns: BTreeMap::from([(0, 6)]),
            p_vectors_outside_level_3: 1,
            p_sub_mb_types: BTreeMap::from([(0, 1), (1, 1), (2, 1), (3, 1)]),
            p_vector_predictors: BTreeMap::from([
                (Predictor::Left, 3),
                (Predictor::Above, 1),
                (Predictor::Median, 9),
                (Predictor::Directional16x8, 2),
                (Predictor::Directional8x16, 3),
            ]),
            ..oracle::Histogram::default()
        }
    );
}

#[test]
fn the_opposing_scene_moves_its_two_regions_two_samples_a_picture_in_opposite_directions() {
    let scene = common::scene::opposing(64, 48, 3);
    // 48 rows are three macroblock rows; the middle one holds the boundary, eight rows in.
    assert_eq!(common::scene::boundary_row(48), 24);
    assert_eq!(common::scene::boundary_row(240), 120);
    for t in 0..2 {
        let (now, next) = (&scene[t], &scene[t + 1]);
        assert_eq!((now.y.len(), now.u.len()), (64 * 48, 32 * 24));
        for y in 0..48 {
            let (now_row, next_row) = (&now.y[y * 64..][..64], &next.y[y * 64..][..64]);
            if y < 24 {
                assert_eq!(next_row[..62], now_row[2..], "row {y} moves left");
            } else {
                assert_eq!(next_row[2..], now_row[..62], "row {y} moves right");
            }
            assert!(next_row != now_row, "row {y} moves");
        }
        // Chroma moves one chroma sample a picture, with the boundary at chroma row 12.
        for y in 0..24 {
            let (now_row, next_row) = (&now.u[y * 32..][..32], &next.u[y * 32..][..32]);
            if y < 12 {
                assert_eq!(next_row[..31], now_row[1..], "chroma row {y} moves left");
            } else {
                assert_eq!(next_row[1..], now_row[..31], "chroma row {y} moves right");
            }
        }
        assert!(next.v != now.v && now.u != now.v);
    }
}

#[test]
fn sixty_moving_pictures_use_every_partition_shape_and_predictor_and_decode_alike_four_ways() {
    let source = common::scene::moving(320, 240, 60);
    // `encode_and_decode` holds the four decodes byte-identical.
    let run = oracle::encode_and_decode(config_for(320, 240, 28), &source);
    assert_eq!(run.jm.len(), 60);
    let histogram = &run.histogram;
    assert_eq!(histogram.p_pictures, 59);
    for (mb_type, name) in [(1, "P_L0_16x8"), (2, "P_L0_8x16"), (3, "P_8x8")] {
        assert!(
            histogram.p_mb_types.contains_key(&mb_type),
            "{name}: {:?}",
            histogram.p_mb_types
        );
    }
    assert_eq!(
        histogram.p_sub_mb_types.keys().copied().collect::<Vec<_>>(),
        [0, 1, 2, 3],
        "8x8, 8x4, 4x8 and 4x4 sub-partitions: {:?}",
        histogram.p_sub_mb_types
    );
    assert_eq!(
        histogram
            .p_vector_predictors
            .keys()
            .copied()
            .collect::<Vec<_>>(),
        [
            Predictor::Left,
            Predictor::Above,
            Predictor::AboveRight,
            Predictor::Median,
            Predictor::Directional16x8,
            Predictor::Directional8x16
        ],
        "every predictor kind: {:?}",
        histogram.p_vector_predictors
    );
    assert_eq!(histogram.p_vectors_outside_level_3, 0);
    // Measured: 102 P_L0_16x8, 153 P_L0_8x16 and 577 P_8x8 macroblocks; 1345, 217, 702 and 44 blocks
    // of the four sub-partition shapes; 1285 vectors predicted from the left, 22 from above, 3 from
    // above-right, 10774 by the median, 185 and 289 by the two directional rules.
}

#[test]
fn partitions_make_the_stream_of_two_regions_moving_apart_a_twentieth_smaller() {
    let source = common::scene::opposing(320, 240, 30);
    let with = oracle::encode_and_decode(config_for(320, 240, 28), &source);
    let without = oracle::encode_and_decode_with(
        Encoder::with_tools(config_for(320, 240, 28), Tools::NoPartitions)
            .expect("the config is valid"),
        &source,
    );
    assert_eq!(
        (with.histogram.p_pictures, without.histogram.p_pictures),
        (29, 29),
        "both streams are one IDR picture and P pictures"
    );
    assert_eq!(
        without
            .histogram
            .p_mb_types
            .range(1..5)
            .map(|(_, count)| count)
            .sum::<usize>(),
        0,
        "with partitions switched off every inter macroblock is 16x16: {:?}",
        without.histogram.p_mb_types
    );
    let (with_bytes, without_bytes) = (stream_bytes(&with.encoded), stream_bytes(&without.encoded));
    let (with_psnr, without_psnr) = (
        oracle::psnr(&source, &with.decoder),
        oracle::psnr(&source, &without.decoder),
    );
    assert!(
        with_bytes * 20 <= without_bytes * 19,
        "{with_bytes} bytes with partitions, {without_bytes} bytes without"
    );
    assert!(
        with_psnr[0] >= without_psnr[0] - 0.1,
        "luma {} dB with partitions, {} dB without",
        with_psnr[0],
        without_psnr[0]
    );
    // The row of macroblocks on the boundary is cut into two 16x8 partitions.
    assert!(
        with.histogram.p_mb_types[&1] >= 500,
        "P_L0_16x8: {:?}",
        with.histogram.p_mb_types
    );
    // Measured: 30,481 bytes at 36.72 dB luma and 36.80 dB for each chroma plane, against 68,385 bytes
    // at 36.68, 36.84 and 36.84 dB without partitions. Frozen just beyond.
    assert!(with_bytes <= 30_800, "{with_bytes} bytes");
    assert!(
        with_psnr[0] >= 36.7 && with_psnr[1] >= 36.7 && with_psnr[2] >= 36.7,
        "PSNR {with_psnr:?}"
    );
}

#[test]
fn with_partitions_switched_off_vectors_are_still_refined_to_half_samples() {
    // A uniform pan of half a sample never cuts a macroblock, so the stream without partitions is the
    // stream with every tool, byte for byte, and its vectors point at half samples.
    let source = common::scene::half_pan(160, 96, 6);
    let encode = |tools: Tools| -> Vec<EncodedFrame> {
        let mut encoder =
            Encoder::with_tools(config_for(160, 96, 28), tools).expect("the config is valid");
        source
            .iter()
            .map(|frame| encoder.encode(frame).expect("the picture encodes"))
            .collect()
    };
    let (without, all) = (encode(Tools::NoPartitions), encode(Tools::All));
    assert_eq!(without, all);
    let histogram = oracle::histogram(&without);
    assert_eq!(histogram.p_pictures, 5);
    assert!(
        histogram.p_16x16_vectors_at_half_samples > 0,
        "vectors at half samples: {histogram:?}"
    );
}
