//! Counter survives the encoder: the counter drawn by the camera is read back exactly after
//! encoding and decoding, and a picture without the sync pattern reads as no counter.

use wisesip_h264::{Decoder, Encoder, EncoderConfig, Frame};
use wisesip_video::{Camera, read_counter};

const PICTURES: u32 = 300;

fn call_settings() -> EncoderConfig {
    EncoderConfig {
        width: 640,
        height: 480,
        fps: 15,
        bitrate_bps: 900_000,
        fixed_qp: None,
        keyframe_interval: 150,
        max_keyframe_bytes: 24_000,
    }
}

/// Encodes camera pictures 0..PICTURES and returns the decoded pictures in output order.
fn round_trip(config: EncoderConfig) -> Vec<Frame> {
    let mut encoder = Encoder::new(config).expect("encoder");
    let mut decoder = Decoder::new();
    let mut decoded = Vec::new();
    for n in 0..PICTURES {
        let encoded = encoder.encode(&Camera::frame(n)).expect("encode");
        for nal in &encoded.nals {
            decoder.decode_nal(nal).expect("decode");
        }
        while let Some(frame) = decoder.next_frame() {
            decoded.push(frame);
        }
    }
    decoder.flush();
    while let Some(frame) = decoder.next_frame() {
        decoded.push(frame);
    }
    decoded
}

fn assert_counters_exact(decoded: &[Frame]) {
    assert_eq!(decoded.len(), PICTURES as usize);
    for (n, frame) in decoded.iter().enumerate() {
        assert_eq!(read_counter(frame), Some(n as u32), "picture {n}");
    }
}

#[test]
fn reads_the_counter_of_an_unencoded_picture() {
    assert_eq!(read_counter(&Camera::frame(1234)), Some(1234));
}

#[test]
fn the_camera_picture_is_640x480_i420_and_moves() {
    let a = Camera::frame(1);
    let b = Camera::frame(2);
    assert_eq!((a.width, a.height), (640, 480));
    assert_eq!(a.y.len(), 640 * 480);
    assert_eq!((a.u.len(), a.v.len()), (320 * 240, 320 * 240));
    assert_ne!(a.y, b.y);
}

#[test]
fn every_counter_is_exact_after_encoding_at_the_call_settings() {
    assert_counters_exact(&round_trip(call_settings()));
}

#[test]
fn every_counter_is_exact_after_encoding_at_qp_51() {
    let config = EncoderConfig {
        fixed_qp: Some(51),
        ..call_settings()
    };
    assert_counters_exact(&round_trip(config));
}

fn flat(luma: u8) -> Frame {
    Frame {
        width: 640,
        height: 480,
        poc: 0,
        y: vec![luma; 640 * 480],
        u: vec![128; 320 * 240],
        v: vec![128; 320 * 240],
    }
}

#[test]
fn a_grey_picture_reads_as_no_counter() {
    assert_eq!(read_counter(&flat(128)), None);
    assert_eq!(read_counter(&flat(0)), None);
    assert_eq!(read_counter(&flat(255)), None);
}

#[test]
fn noise_reads_as_no_counter() {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    for _ in 0..200 {
        let mut frame = flat(0);
        for sample in &mut frame.y {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            *sample = (state >> 24) as u8;
        }
        assert_eq!(read_counter(&frame), None);
    }
}

#[test]
fn a_picture_of_another_size_reads_as_no_counter() {
    let mut frame = Camera::frame(5);
    frame.width = 320;
    frame.height = 240;
    assert_eq!(read_counter(&frame), None);
}
