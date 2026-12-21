//! Release benchmark of the encoder: encodes the `moving` scene at 640x480 and fixed QP 28 and asserts
//! at least 60 pictures per second (4 times real time at 15 fps, the margin the decoder gate uses).
//! It refuses to run in a debug build.
//!
//! Usage: `cargo run -p wisesip-h264 --release --example encode_bench`

use std::time::Instant;

use wisesip_h264::{Encoder, EncoderConfig};

// The test scenes; the bench uses one of them.
#[allow(dead_code)]
#[path = "../tests/common/scene.rs"]
mod scene;

/// The floor in pictures per second.
const MIN_PICTURES_PER_SEC: f64 = 60.0;
const PICTURES: usize = 60;
/// Timed passes over the scene, after one that warms up.
const PASSES: usize = 3;

fn main() {
    if cfg!(debug_assertions) {
        eprintln!("encode_bench measures a release build: run it with --release");
        std::process::exit(1);
    }
    let source = scene::moving(640, 480, PICTURES);
    let encode = || -> usize {
        let mut encoder = Encoder::new(EncoderConfig {
            width: 640,
            height: 480,
            fps: 15,
            bitrate_bps: 0,
            fixed_qp: Some(28),
            keyframe_interval: 0,
            max_keyframe_bytes: 0,
        })
        .expect("the config is valid");
        source
            .iter()
            .map(|frame| {
                let encoded = encoder.encode(frame).expect("the picture encodes");
                encoded.nals.iter().map(Vec::len).sum::<usize>()
            })
            .sum()
    };

    let bytes = encode();
    let start = Instant::now();
    for _ in 0..PASSES {
        assert_eq!(encode(), bytes, "every pass writes the same stream");
    }
    let elapsed = start.elapsed().as_secs_f64();
    let pictures_per_sec = (PASSES * PICTURES) as f64 / elapsed;
    println!(
        "scene: moving, 640x480, {PICTURES} pictures at QP 28 (one IDR picture, then P pictures), \
         {bytes} bytes\nelapsed: {elapsed:.4} s over {PASSES} passes\nrate: {pictures_per_sec:.1} \
         pictures/s (floor: {MIN_PICTURES_PER_SEC:.1} pictures/s)"
    );
    if pictures_per_sec < MIN_PICTURES_PER_SEC {
        eprintln!(
            "FAIL: {pictures_per_sec:.1} pictures/s is below {MIN_PICTURES_PER_SEC:.1} pictures/s"
        );
        std::process::exit(1);
    }
}
