//! M4, half- and quarter-sample motion: the best whole-sample vector of a P_L0_16x16 macroblock is
//! refined to half and then quarter samples, through the one test seam (`oracle::encode_and_decode`).

mod common;

use std::collections::BTreeMap;

use wisesip_h264::enc::Tools;
use wisesip_h264::{EncodedFrame, Encoder, EncoderConfig, Frame};

use common::oracle::{self, Run};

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

/// `source` at 320x240 and QP 28 through the four decodes, with every tool and with refinement off.
fn refined_and_whole(source: &[Frame]) -> (Run, Run) {
    let refined = oracle::encode_and_decode(config_for(320, 240, 28), source);
    let whole = oracle::encode_and_decode_with(
        Encoder::with_tools(config_for(320, 240, 28), Tools::WholeSampleMotion)
            .expect("the config is valid"),
        source,
    );
    assert_eq!(
        (refined.histogram.p_pictures, whole.histogram.p_pictures),
        (source.len() - 1, source.len() - 1),
        "both streams are one IDR picture and P pictures"
    );
    assert_eq!(
        (
            whole.histogram.p_16x16_vectors_at_half_samples,
            whole.histogram.p_16x16_vectors_at_quarter_samples
        ),
        (0, 0),
        "with refinement switched off every vector points at whole samples"
    );
    (refined, whole)
}

#[test]
fn refinement_makes_the_half_pan_stream_a_tenth_smaller_with_vectors_at_half_samples() {
    let source = common::scene::half_pan(320, 240, 30);
    let (refined, whole) = refined_and_whole(&source);
    let (refined_bytes, whole_bytes) =
        (stream_bytes(&refined.encoded), stream_bytes(&whole.encoded));
    let psnr = oracle::psnr(&source, &refined.decoder);
    assert!(
        refined_bytes * 10 <= whole_bytes * 9,
        "{refined_bytes} bytes refined, {whole_bytes} bytes whole-sample"
    );
    assert!(
        refined.histogram.p_16x16_vectors_at_half_samples > 0,
        "vectors at half samples"
    );
    assert_eq!(refined.histogram.p_vectors_outside_level_3, 0);
    // Measured: 39,022 bytes at 36.68 dB luma and 37.44 and 37.45 dB chroma, against 144,226 bytes at
    // whole samples. Frozen just beyond, so a worse refinement shows.
    assert!(refined_bytes <= 39_500, "{refined_bytes} bytes");
    assert!(
        psnr[0] >= 36.6 && psnr[1] >= 37.4 && psnr[2] >= 37.4,
        "PSNR {psnr:?}"
    );
}

#[test]
fn refinement_follows_a_pan_of_a_quarter_sample_with_vectors_at_quarter_samples() {
    // A pan of exactly half a sample leaves nothing for a quarter-sample vector to gain, so the
    // quarter-sample positions show on the same texture moving a quarter of a sample a picture.
    let source = common::scene::quarter_pan(320, 240, 30);
    let (refined, whole) = refined_and_whole(&source);
    let (refined_bytes, whole_bytes) =
        (stream_bytes(&refined.encoded), stream_bytes(&whole.encoded));
    let psnr = oracle::psnr(&source, &refined.decoder);
    assert!(
        refined_bytes * 10 <= whole_bytes * 9,
        "{refined_bytes} bytes refined, {whole_bytes} bytes whole-sample"
    );
    assert!(
        refined.histogram.p_16x16_vectors_at_quarter_samples > 0,
        "vectors at quarter samples"
    );
    assert_eq!(refined.histogram.p_vectors_outside_level_3, 0);
    // Measured: 41,857 bytes at 37.87 dB luma and 37.36 and 37.32 dB chroma, against 162,277 bytes at
    // whole samples.
    assert!(refined_bytes <= 42_300, "{refined_bytes} bytes");
    assert!(
        psnr[0] >= 37.8 && psnr[1] >= 37.3 && psnr[2] >= 37.3,
        "PSNR {psnr:?}"
    );
}

#[test]
fn refined_moving_pictures_decode_alike_four_ways_with_no_vector_outside_level_3() {
    let source = common::scene::moving(320, 240, 60);
    // `encode_and_decode` holds the four decodes byte-identical.
    let run = oracle::encode_and_decode(config_for(320, 240, 28), &source);
    assert_eq!(run.jm.len(), 60);
    assert_eq!(run.histogram.p_pictures, 59);
    assert!(run.histogram.p_mb_types[&0] > 0);
    // Measured: 15 vectors at half samples and 180 at quarter samples.
    assert!(
        run.histogram.p_16x16_vectors_at_half_samples > 0
            && run.histogram.p_16x16_vectors_at_quarter_samples > 0,
        "the stream under test has vectors between whole samples"
    );
    assert_eq!(run.histogram.p_vectors_outside_level_3, 0);
}

#[test]
fn the_histogram_counts_hand_written_vectors_at_half_and_quarter_samples_and_outside_level_3() {
    // A picture of 3 x 2 macroblocks, every one P_L0_16x16; the vectors are in quarter samples.
    let histogram = oracle::hand_p_histogram(|w| {
        // Macroblock 0, no neighbour: (2, 0), half a sample to the right.
        w.ue(0); // mb_skip_run
        oracle::hand_p_16x16(w, [2, 0]);
        // Macroblock 1, predicted from the left (2, 0): (1, 4), a quarter sample.
        w.ue(0);
        oracle::hand_p_16x16(w, [-1, 4]);
        // Macroblock 2, predicted from the left (1, 4): (4, 2), half a sample down, and out of the
        // picture to the right.
        w.ue(0);
        oracle::hand_p_16x16(w, [3, -2]);
        // Macroblock 3, the median of nothing (0, 0), above (2, 0) and above-right (1, 4), so (1, 0):
        // (2, 2), half a sample each way, out of the picture at the bottom.
        w.ue(0);
        oracle::hand_p_16x16(w, [1, 2]);
        // Macroblock 4, the median of (2, 2), (1, 4) and (4, 2), so (2, 2): (2, 3), half a sample across
        // and three quarters down, which is a quarter-sample position.
        w.ue(0);
        oracle::hand_p_16x16(w, [0, 1]);
        // Macroblock 5, the median of left (2, 3), above (4, 2) and above-left (1, 4), so (2, 3):
        // (4, -1028), a quarter sample beyond the 256 samples up that level 3 allows.
        w.ue(0);
        oracle::hand_p_16x16(w, [2, -1031]);
    });
    assert_eq!(
        histogram,
        oracle::Histogram {
            nal_unit_types: BTreeMap::from([(1, 1), (7, 1), (8, 1)]),
            p_pictures: 1,
            p_mb_types: BTreeMap::from([(0, 6)]),
            p_16x16_with_vector_difference: 6,
            p_16x16_vectors_outside_picture: 4,
            p_inter_coded_block_patterns: BTreeMap::from([(0, 6)]),
            p_16x16_vectors_at_quarter_samples: 2,
            p_16x16_vectors_at_half_samples: 3,
            p_vectors_outside_level_3: 1,
            p_vector_predictors: BTreeMap::from([
                (oracle::Predictor::Left, 2),
                (oracle::Predictor::Median, 4),
            ]),
            ..oracle::Histogram::default()
        }
    );
}

#[test]
fn level_3_allows_vectors_of_2048_samples_across_and_256_samples_up_or_down() {
    assert!(!oracle::outside_level_3([0, 0]));
    assert!(!oracle::outside_level_3([-8192, -1024]));
    assert!(!oracle::outside_level_3([8191, 1023]));
    assert!(oracle::outside_level_3([-8193, 0]));
    assert!(oracle::outside_level_3([8192, 0]));
    assert!(oracle::outside_level_3([0, -1025]));
    assert!(oracle::outside_level_3([0, 1024]));
}

#[test]
fn the_half_pan_scene_moves_half_a_sample_to_the_left_with_every_picture() {
    let scene = common::scene::half_pan(64, 48, 5);
    assert_eq!(scene.len(), 5);
    for t in 0..3 {
        let (now, later) = (&scene[t], &scene[t + 2]);
        assert_eq!((now.width, now.height), (64, 48));
        assert_eq!(
            (now.y.len(), now.u.len(), now.v.len()),
            (64 * 48, 32 * 24, 32 * 24)
        );
        // Two pictures on, every luma sample is the one that was a whole sample to its right.
        for y in 0..48 {
            assert_eq!(
                later.y[y * 64..y * 64 + 63],
                now.y[y * 64 + 1..y * 64 + 64],
                "row {y} of picture {t}"
            );
        }
        // One picture on is neither the picture itself nor that whole-sample move of it: the mean
        // difference to both is above 4 grey levels.
        let next = &scene[t + 1];
        let mean_difference = |a: &[u8], b: &[u8]| -> f64 {
            let total: u32 = a
                .iter()
                .zip(b)
                .map(|(&a, &b)| u32::from(a.abs_diff(b)))
                .sum();
            f64::from(total) / a.len() as f64
        };
        assert!(mean_difference(&next.y, &now.y) > 4.0);
        assert!(mean_difference(&next.y, &later.y) > 4.0);
        // Chroma moves too, a quarter of a chroma sample a picture: slowly, but it changes.
        assert!(next.u != now.u && next.v != now.v);
        assert!(now.u != now.v);
    }
    // The texture fills the range without clipping.
    let (min, max) = (scene[0].y.iter().min(), scene[0].y.iter().max());
    assert!(
        min < Some(&40) && min > Some(&0) && max > Some(&215) && max < Some(&255),
        "{min:?} {max:?}"
    );
}

#[test]
fn the_quarter_pan_scene_is_the_half_pan_texture_at_half_the_speed() {
    let (quarter, half) = (
        common::scene::quarter_pan(64, 48, 5),
        common::scene::half_pan(64, 48, 3),
    );
    assert_eq!(quarter.len(), 5);
    for t in 0..3 {
        assert_eq!(quarter[2 * t], half[t], "picture {t} of the half pan");
    }
    assert!(quarter[1] != quarter[0] && quarter[1] != quarter[2]);
}
