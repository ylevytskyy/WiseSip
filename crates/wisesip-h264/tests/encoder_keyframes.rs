//! M4, keyframe control: a keyframe on request and every `keyframe_interval` pictures, and frame
//! numbering over long runs, through the one test seam (the four decodes of `oracle`).

mod common;

use wisesip_h264::headers::{ParameterSets, Pps, SliceHeader, Sps};
use wisesip_h264::nal::remove_emulation_prevention;
use wisesip_h264::{EncodeError, EncodedFrame, Encoder, EncoderConfig, Frame};

use common::oracle::{self, Run};

fn config_for(width: u32, height: u32) -> EncoderConfig {
    EncoderConfig {
        width,
        height,
        fps: 15,
        bitrate_bps: 0,
        fixed_qp: Some(28),
        keyframe_interval: 0,
        max_keyframe_bytes: 0,
    }
}

/// [`oracle::encode_and_decode`] with a keyframe requested before each picture of `requests`.
fn encode_and_decode(config: EncoderConfig, source: &[Frame], requests: &[usize]) -> Run {
    let mut encoder = Encoder::new(config).expect("the config is valid");
    let mut encoded = Vec::new();
    let mut reconstruction = Vec::new();
    for (i, frame) in source.iter().enumerate() {
        if requests.contains(&i) {
            encoder.request_keyframe();
        }
        encoded.push(encoder.encode(frame).expect("the picture encodes"));
        reconstruction.push(encoder.reconstruction().expect("a reconstruction").clone());
    }
    let (width, height) = (source[0].width, source[0].height);
    let stream = oracle::annex_b(&encoded);
    let decoder = oracle::decode_with_decoder(&encoded).unwrap_or_else(|e| panic!("{e}"));
    let ffmpeg = oracle::decode_with_ffmpeg(&oracle::ffmpeg_path(), &stream, width, height)
        .unwrap_or_else(|e| panic!("{e}"));
    let jm_pictures = encoded.len().min(oracle::JM_MAX_PICTURES);
    let jm = oracle::decode_with_jm(
        &oracle::jm_path(),
        &oracle::annex_b(&encoded[..jm_pictures]),
        width,
        height,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    oracle::compare_four(&reconstruction, &decoder, &ffmpeg, &jm).unwrap_or_else(|e| panic!("{e}"));
    let histogram = oracle::histogram(&encoded);
    Run {
        encoded,
        reconstruction,
        decoder,
        ffmpeg,
        jm,
        histogram,
    }
}

/// The `idr_pic_id` of every keyframe of `encoded`, read from its slice header.
fn idr_pic_ids(encoded: &[EncodedFrame]) -> Vec<u32> {
    let mut sets = ParameterSets::new();
    let rbsp = |nal: &[u8]| remove_emulation_prevention(&nal[1..]);
    sets.insert_sps(Sps::parse(&rbsp(&encoded[0].nals[0])).expect("SPS"));
    sets.insert_pps(Pps::parse(&rbsp(&encoded[0].nals[1])).expect("PPS"));
    encoded
        .iter()
        .filter(|e| e.keyframe)
        .map(|e| {
            let nal = &e.nals[2];
            SliceHeader::parse(nal[0] & 0x1f, (nal[0] >> 5) & 3, &rbsp(nal), &sets)
                .expect("slice header")
                .idr_pic_id
                .expect("an IDR slice")
        })
        .collect()
}

/// The indices of the keyframes of `run`.
fn keyframes(run: &Run) -> Vec<usize> {
    (0..run.encoded.len())
        .filter(|&i| run.encoded[i].keyframe)
        .collect()
}

#[test]
fn a_requested_keyframe_is_an_idr_picture_a_fresh_decoder_can_start_from() {
    let source = common::scene::moving(64, 48, 12);
    let run = encode_and_decode(config_for(64, 48), &source, &[7]);
    assert_eq!(keyframes(&run), [0, 7]);
    let nals = &run.encoded[7].nals;
    let types: Vec<u8> = nals.iter().map(|nal| nal[0] & 0x1f).collect();
    assert_eq!(types, [7, 8, 5], "SPS, PPS and an IDR slice");
    assert_eq!(nals[..2], run.encoded[0].nals[..2]);
    let fresh = oracle::decode_with_decoder(&run.encoded[7..]).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(fresh.len(), 5);
    assert_eq!(oracle::first_difference(&fresh, &run.decoder[7..]), None);
}

#[test]
fn three_requested_keyframes_in_a_row_are_three_pictures_to_every_decoder() {
    let source = common::scene::moving(64, 48, 8);
    let run = encode_and_decode(config_for(64, 48), &source, &[3, 4, 5]);
    assert_eq!(keyframes(&run), [0, 3, 4, 5]);
    // A decoder tells consecutive IDR pictures apart by `idr_pic_id` alone; one that took two for one
    // picture would output fewer than 8.
    assert_eq!(
        [run.decoder.len(), run.ffmpeg.len(), run.jm.len()],
        [8, 8, 8]
    );
    assert_eq!(run.histogram.idr_pictures, 4);
    assert_eq!(idr_pic_ids(&run.encoded), [0, 1, 2, 3]);
}

#[test]
fn with_an_interval_of_30_pictures_0_30_and_60_are_the_keyframes() {
    let source = common::scene::moving(64, 48, 70);
    let run = encode_and_decode(
        EncoderConfig {
            keyframe_interval: 30,
            ..config_for(64, 48)
        },
        &source,
        &[],
    );
    assert_eq!(keyframes(&run), [0, 30, 60]);
}

#[test]
fn a_requested_keyframe_starts_the_interval_again() {
    let source = common::scene::moving(64, 48, 25);
    let run = encode_and_decode(
        EncoderConfig {
            keyframe_interval: 10,
            ..config_for(64, 48)
        },
        &source,
        &[4],
    );
    assert_eq!(keyframes(&run), [0, 4, 14, 24]);
}

#[test]
fn six_hundred_pictures_after_one_keyframe_wrap_the_frame_number_twice_and_decode_alike() {
    let source = common::scene::moving(64, 48, 600);
    let run = encode_and_decode(config_for(64, 48), &source, &[]);
    assert_eq!(keyframes(&run), [0]);
    // frame_num counts modulo 256: it passes 255 at pictures 255 and 511.
    assert_eq!(run.decoder.len(), 600);
    assert_eq!(run.ffmpeg.len(), 600);
    assert_eq!(run.histogram.p_pictures, 599);
}

#[test]
fn a_request_before_the_first_picture_asks_for_nothing_more() {
    let source = common::scene::moving(64, 48, 4);
    let run = encode_and_decode(config_for(64, 48), &source, &[0]);
    assert_eq!(keyframes(&run), [0]);
}

#[test]
fn the_rate_counts_the_sps_and_pps_of_every_keyframe() {
    // One macroblock, every picture a keyframe: 11 of a picture's bytes are SPS and PPS, and its share
    // of 6,000 bit/s at 15 pictures a second is 50 bytes. Measured: 5,774 bit/s, settled at QP 25 with
    // a slice of 39 bytes. Counting the slices alone the stream would settle near 61 bytes a picture.
    let source = common::scene::static_scene(16, 16, 90);
    let run = encode_and_decode(
        EncoderConfig {
            fixed_qp: None,
            bitrate_bps: 6_000,
            keyframe_interval: 1,
            ..config_for(16, 16)
        },
        &source,
        &[],
    );
    assert_eq!(keyframes(&run).len(), 90);
    let bytes: usize = run.encoded.iter().flat_map(|e| &e.nals).map(Vec::len).sum();
    assert!(bytes * 8 * 15 <= 6_000 * 90, "{bytes} bytes");
    assert!(bytes * 8 * 15 >= 5_400 * 90, "{bytes} bytes");
}

#[test]
fn every_keyframe_of_an_interval_is_held_to_the_cap() {
    let source = common::scene::moving(320, 240, 60);
    let run = encode_and_decode(
        EncoderConfig {
            fixed_qp: None,
            bitrate_bps: 300_000,
            keyframe_interval: 15,
            max_keyframe_bytes: 6_000,
            ..config_for(320, 240)
        },
        &source,
        &[],
    );
    assert_eq!(keyframes(&run), [0, 15, 30, 45]);
    let sizes: Vec<(u8, usize)> = keyframes(&run)
        .into_iter()
        .map(|i| {
            let e = &run.encoded[i];
            (e.qp, e.nals.iter().map(Vec::len).sum())
        })
        .collect();
    assert!(sizes.iter().all(|&(_, bytes)| bytes <= 6_000), "{sizes:?}");
    // Each of the later keyframes was over the cap at the QP the rate called for.
    let before: Vec<u8> = [14, 29, 44].map(|i| run.encoded[i].qp).to_vec();
    let at: Vec<u8> = sizes[1..].iter().map(|&(qp, _)| qp).collect();
    assert!(
        at.iter().zip(&before).all(|(at, before)| at > before),
        "QP of the keyframes {at:?}, of the pictures before them {before:?}"
    );
}

#[test]
fn idr_pic_id_counts_every_keyframe_and_starts_again_after_65535() {
    // One macroblock, every picture a keyframe, 4 pictures past the wrap.
    let source = common::scene::static_scene(16, 16, 1);
    let mut encoder = Encoder::new(EncoderConfig {
        fixed_qp: Some(51),
        keyframe_interval: 1,
        ..config_for(16, 16)
    })
    .expect("the config is valid");
    let encoded: Vec<EncodedFrame> = (0..65_540)
        .map(|_| encoder.encode(&source[0]).expect("the picture encodes"))
        .collect();
    let ids = idr_pic_ids(&encoded);
    let expected: Vec<u32> = (0..65_540).map(|i| i % 65_536).collect();
    assert!(ids == expected, "idr_pic_id does not count modulo 65536");
    let decoded = oracle::decode_with_decoder(&encoded).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(decoded.len(), 65_540);
    // Around the wrap ffmpeg sees every picture too.
    let tail = &encoded[65_530..];
    let ffmpeg = oracle::decode_with_ffmpeg(&oracle::ffmpeg_path(), &oracle::annex_b(tail), 16, 16)
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(oracle::first_difference(&ffmpeg, &decoded[65_530..]), None);
}

#[test]
fn a_requested_keyframe_is_held_to_the_cap() {
    let source = common::scene::moving(320, 240, 30);
    let run = encode_and_decode(
        EncoderConfig {
            fixed_qp: None,
            bitrate_bps: 300_000,
            max_keyframe_bytes: 6_000,
            ..config_for(320, 240)
        },
        &source,
        &[20],
    );
    assert_eq!(keyframes(&run), [0, 20]);
    let bytes: usize = run.encoded[20].nals.iter().map(Vec::len).sum();
    assert!(bytes <= 6_000, "{bytes} bytes");
    // At the QP the rate called for it was over the cap.
    assert!(run.encoded[20].qp > run.encoded[19].qp);
}

#[test]
fn a_request_outlasts_a_frame_that_is_refused() {
    let source = common::scene::moving(64, 48, 3);
    let mut encoder = Encoder::new(config_for(64, 48)).expect("the config is valid");
    assert!(
        encoder
            .encode(&source[0])
            .expect("the picture encodes")
            .keyframe
    );
    encoder.request_keyframe();
    let wrong = common::scene::moving(32, 32, 1);
    assert_eq!(
        encoder.encode(&wrong[0]),
        Err(EncodeError::FrameSizeMismatch)
    );
    assert!(
        encoder
            .encode(&source[1])
            .expect("the picture encodes")
            .keyframe
    );
    assert!(
        !encoder
            .encode(&source[2])
            .expect("the picture encodes")
            .keyframe
    );
}
