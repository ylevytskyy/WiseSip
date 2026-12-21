//! M4, rate control: one QP per picture follows a virtual buffer toward `bitrate_bps`, and a keyframe's
//! QP is raised until the picture fits `max_keyframe_bytes`, through the one test seam
//! (`oracle::encode_and_decode`). The rate is what the plan measures: the bytes of all NAL units, SPS and
//! PPS included, over the pictures' duration.

mod common;

use wisesip_h264::headers::{ParameterSets, Pps, SliceHeader, Sps};
use wisesip_h264::nal::remove_emulation_prevention;
use wisesip_h264::{EncodedFrame, EncoderConfig};

use common::oracle;

const FPS: u32 = 15;
const MAX_KEYFRAME_BYTES: u32 = 24_000;

fn config_for(bitrate_bps: u32) -> EncoderConfig {
    EncoderConfig {
        width: 640,
        height: 480,
        fps: FPS,
        bitrate_bps,
        fixed_qp: None,
        keyframe_interval: 0,
        max_keyframe_bytes: MAX_KEYFRAME_BYTES,
    }
}

fn picture_bytes(encoded: &EncodedFrame) -> usize {
    encoded.nals.iter().map(Vec::len).sum()
}

/// The average rate of `encoded` in bit/s at `fps`.
fn bits_per_second_at(encoded: &[EncodedFrame], fps: u32) -> f64 {
    let bytes: usize = encoded.iter().map(picture_bytes).sum();
    bytes as f64 * 8.0 * f64::from(fps) / encoded.len() as f64
}

/// The average rate of `encoded` in bit/s at [`FPS`].
fn bits_per_second(encoded: &[EncodedFrame]) -> f64 {
    bits_per_second_at(encoded, FPS)
}

/// The QP each slice header of `encoded` carries: `pic_init_qp` 26 plus `slice_qp_delta`.
fn slice_qps(encoded: &[EncodedFrame]) -> Vec<i32> {
    let mut sets = ParameterSets::new();
    let rbsp = |nal: &[u8]| remove_emulation_prevention(&nal[1..]);
    sets.insert_sps(Sps::parse(&rbsp(&encoded[0].nals[0])).expect("SPS"));
    sets.insert_pps(Pps::parse(&rbsp(&encoded[0].nals[1])).expect("PPS"));
    encoded
        .iter()
        .map(|e| {
            let nal = e.nals.last().expect("a slice");
            let header = SliceHeader::parse(nal[0] & 0x1f, (nal[0] >> 5) & 3, &rbsp(nal), &sets)
                .expect("slice header");
            26 + header.slice_qp_delta
        })
        .collect()
}

/// A 320x240 config at `bitrate_bps` without a keyframe cap.
fn small_config(bitrate_bps: u32) -> EncoderConfig {
    EncoderConfig {
        width: 320,
        height: 240,
        max_keyframe_bytes: 0,
        ..config_for(bitrate_bps)
    }
}

fn qps(encoded: &[EncodedFrame]) -> Vec<u8> {
    encoded.iter().map(|e| e.qp).collect()
}

#[test]
fn a_static_scene_brings_the_qp_down_to_10_under_the_target_rate() {
    let source = common::scene::static_scene(640, 480, 150);
    let run = oracle::encode_and_decode(config_for(900_000), &source);
    let qps = qps(&run.encoded);
    assert_eq!(qps.last(), Some(&10), "QP per picture: {qps:?}");
    // Once settled it stays: a still picture costs less than its share of the rate at QP 10.
    // Measured: QP 10 from picture 67 on.
    assert!(
        qps[100..].iter().all(|&qp| qp == 10),
        "QP per picture: {qps:?}"
    );
    let rate = bits_per_second(&run.encoded);
    assert!(rate < 900_000.0, "{rate:.0} bit/s, QP per picture: {qps:?}");
}

#[test]
fn three_hundred_moving_pictures_hold_900_kbit_per_second_at_the_quality_floors() {
    let source = common::scene::moving(640, 480, 300);
    let run = oracle::encode_and_decode(config_for(900_000), &source);
    let qps = qps(&run.encoded);
    let rate = bits_per_second(&run.encoded);
    assert!(
        rate <= 900_000.0,
        "{rate:.0} bit/s, QP per picture: {qps:?}"
    );
    // Under four fifths of the target the stream wastes what it was given, unless it cannot spend
    // more: the QP is at its lower limit.
    assert!(
        rate >= 720_000.0 || qps[qps.len() / 2..].iter().all(|&qp| qp == 10),
        "{rate:.0} bit/s, QP per picture: {qps:?}"
    );
    // The floors of ruling 2: about 3 dB under what JM makes of the scene at this rate.
    let psnr = oracle::psnr(&source, &run.decoder);
    assert!(
        psnr[0] >= 37.0 && psnr[1] >= 44.5 && psnr[2] >= 44.5,
        "PSNR {psnr:?}"
    );
    let first = picture_bytes(&run.encoded[0]);
    assert!(run.encoded[0].keyframe);
    assert!(
        first <= MAX_KEYFRAME_BYTES as usize,
        "the first picture is {first} bytes at QP {}",
        qps[0]
    );
    // At QP 32 it would be over the cap: the QP is raised no further than it has to be.
    assert_eq!(qps[0], 33);
    assert_eq!(run.histogram.idr_pictures, 1);
    assert_eq!(run.jm.len(), oracle::JM_MAX_PICTURES);
    // Measured: 884,816 bit/s at 38.80 dB luma and 46.93 and 46.91 dB chroma; the first picture is
    // 23,829 bytes at QP 33 and 260 of the 300 pictures are at QP 23. Frozen just beyond, so a
    // controller that wanders or a worse encoder shows.
    assert!(
        psnr[0] >= 38.6 && psnr[1] >= 46.8 && psnr[2] >= 46.8,
        "PSNR {psnr:?}"
    );
}

#[test]
fn three_hundred_moving_pictures_hold_450_kbit_per_second() {
    let source = common::scene::moving(640, 480, 300);
    let run = oracle::encode_and_decode(config_for(450_000), &source);
    let qps = qps(&run.encoded);
    let rate = bits_per_second(&run.encoded);
    assert!(
        rate <= 450_000.0,
        "{rate:.0} bit/s, QP per picture: {qps:?}"
    );
    // Measured: 443,478 bit/s at 38.25 dB luma and 45.65 and 45.64 dB chroma. Frozen just beyond: a
    // controller that held the rate by starving the stream would show here.
    assert!(
        rate >= 430_000.0,
        "{rate:.0} bit/s, QP per picture: {qps:?}"
    );
    let psnr = oracle::psnr(&source, &run.decoder);
    assert!(
        psnr[0] >= 38.1 && psnr[1] >= 45.4 && psnr[2] >= 45.4,
        "PSNR {psnr:?}"
    );
}

#[test]
fn a_keyframe_that_cannot_fit_its_cap_is_written_at_qp_51() {
    let source = common::scene::moving(64, 48, 3);
    let run = oracle::encode_and_decode(
        EncoderConfig {
            width: 64,
            height: 48,
            max_keyframe_bytes: 1,
            ..config_for(900_000)
        },
        &source,
    );
    assert_eq!(run.encoded[0].qp, 51);
    assert!(run.encoded[0].keyframe && !run.encoded[1].keyframe);
    assert!(picture_bytes(&run.encoded[0]) > 1);
}

#[test]
fn a_fixed_qp_stands_against_the_keyframe_cap() {
    let source = common::scene::moving(64, 48, 2);
    let run = oracle::encode_and_decode(
        EncoderConfig {
            width: 64,
            height: 48,
            fixed_qp: Some(20),
            max_keyframe_bytes: 1,
            ..config_for(900_000)
        },
        &source,
    );
    assert_eq!(qps(&run.encoded), [20, 20]);
}

#[test]
fn without_a_cap_the_first_picture_keeps_qp_30() {
    let source = common::scene::moving(640, 480, 1);
    let run = oracle::encode_and_decode(
        EncoderConfig {
            max_keyframe_bytes: 0,
            ..config_for(900_000)
        },
        &source,
    );
    assert_eq!(run.encoded[0].qp, 30);
    // Measured: 31,685 bytes, which is what the cap of the other tests has to bring down.
    let first = picture_bytes(&run.encoded[0]);
    assert!(first > MAX_KEYFRAME_BYTES as usize, "{first} bytes");
}

#[test]
fn the_reported_qp_is_the_qp_of_the_slice_also_for_a_keyframe_encoded_again() {
    let source = common::scene::moving(320, 240, 30);
    let run = oracle::encode_and_decode(
        EncoderConfig {
            max_keyframe_bytes: 6_000,
            ..small_config(300_000)
        },
        &source,
    );
    let qps = qps(&run.encoded);
    assert!(qps[0] > 30, "the keyframe was encoded again: QP {}", qps[0]);
    assert_eq!(
        slice_qps(&run.encoded),
        qps.iter().map(|&qp| i32::from(qp)).collect::<Vec<_>>()
    );
}

#[test]
fn at_30_pictures_per_second_each_picture_gets_half_the_bits() {
    let source = common::scene::moving(320, 240, 150);
    let run = oracle::encode_and_decode(
        EncoderConfig {
            fps: 30,
            ..small_config(300_000)
        },
        &source,
    );
    let rate = bits_per_second_at(&run.encoded, 30);
    // Measured: 280,843 bit/s. Taken for 15 pictures a second the stream would be twice the target.
    assert!(
        (270_000.0..=300_000.0).contains(&rate),
        "{rate:.0} bit/s, QP per picture: {:?}",
        qps(&run.encoded)
    );
}

#[test]
fn a_still_stretch_under_the_rate_is_not_spent_on_the_moving_pictures_after_it() {
    let mut source = common::scene::static_scene(320, 240, 150);
    source.extend(common::scene::moving(320, 240, 60));
    let run = oracle::encode_and_decode(small_config(300_000), &source);
    let moving = &run.encoded[150..];
    let bits: usize = moving.iter().map(picture_bytes).sum::<usize>() * 8;
    // The still pictures leave 4.5 seconds of the rate unspent (measured: 164,604 bit/s of 300,000 over
    // 10 seconds). The buffer keeps one second of it, the range down to QP 10, so the 4 seconds of
    // moving pictures may take their own 1,200,000 bits and that second. Measured: 1,384,752 bits.
    assert!(
        bits <= 1_200_000 + 300_000,
        "{bits} bits, QP per picture: {:?}",
        qps(&run.encoded)
    );
    assert_eq!(run.encoded[150].qp, 10);
}

#[test]
fn a_keyframe_far_over_the_rate_holds_the_qp_at_51_only_while_the_buffer_is_over_its_range() {
    let source = common::scene::moving(320, 240, 30);
    let run = oracle::encode_and_decode(small_config(20_000), &source);
    let qps = qps(&run.encoded);
    // The keyframe is about 3 seconds of the rate (measured: 7,957 bytes); the buffer keeps the one
    // second and a twentieth over which the QP moves and drops the rest, so the P pictures, each under
    // its share at QP 51, bring the QP down again. Measured: QP 51 for two pictures, 44 at the end.
    assert_eq!(qps[..3], [30, 51, 51], "QP per picture: {qps:?}");
    assert!(qps[29] <= 45, "QP per picture: {qps:?}");
}

#[test]
fn a_keyframe_one_byte_over_its_cap_counting_sps_and_pps_is_encoded_again() {
    let source = common::scene::moving(16, 16, 1);
    let config = |max_keyframe_bytes| EncoderConfig {
        width: 16,
        height: 16,
        max_keyframe_bytes,
        ..config_for(900_000)
    };
    let uncapped = oracle::encode_and_decode(config(0), &source);
    let bytes = picture_bytes(&uncapped.encoded[0]);
    assert_eq!(uncapped.encoded[0].nals.len(), 3, "SPS, PPS and the slice");

    let fits = oracle::encode_and_decode(config(bytes as u32), &source);
    assert_eq!(
        fits.encoded[0].qp, 30,
        "a keyframe of exactly the cap stands"
    );
    // The slice alone would fit this cap.
    let over = oracle::encode_and_decode(config(bytes as u32 - 1), &source);
    assert!(over.encoded[0].qp > 30, "QP {}", over.encoded[0].qp);
    assert!(picture_bytes(&over.encoded[0]) < bytes);
}
