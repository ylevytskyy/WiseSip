//! Release benchmark for AC-12: decodes the 640x480 synthetic stream and asserts >= 18.5 Mpixel/s.
//!
//! Usage: `cargo run -p wisesip-h264 --release --example bench -- .cache/h264-conformance/synthetic_640x480`

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use wisesip_h264::Decoder;
use wisesip_h264::nal::NalIter;

/// Minimum decode throughput required by AC-12 (4x 640x480 @ 15 fps = 18.432 Mpixel/s).
const MIN_MPIXEL_PER_SEC: f64 = 18.5;

fn resolve_bitstream(arg: &str) -> Result<PathBuf, String> {
    let mut path = PathBuf::from(arg);
    if !path.exists()
        && let Some(parent) = path.parent()
        && path.file_name().and_then(|s| s.to_str()) == Some("synthetic_640x480")
    {
        let fallback = parent.join("synth_640x480");
        if fallback.exists() {
            path = fallback;
        }
    }
    if path.is_file() {
        return Ok(path);
    }
    if path.is_dir() {
        let mut candidates: Vec<PathBuf> = std::fs::read_dir(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|ext| matches!(ext, "264" | "h264" | "jsv"))
            })
            .collect();
        candidates.sort();
        if let Some(first) = candidates.into_iter().next() {
            return Ok(first);
        }
        return Err(format!("no .264/.h264/.jsv file in {}", path.display()));
    }
    Err(format!("{} does not exist", path.display()))
}

fn sysctl(key: &str) -> Option<String> {
    let out = Command::new("sysctl").args(["-n", key]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn machine_model() -> String {
    let brand = sysctl("machdep.cpu.brand_string");
    let model = sysctl("hw.model");
    match (brand, model) {
        (Some(b), Some(m)) => format!("{b} ({m})"),
        (Some(b), None) => b,
        (None, Some(m)) => m,
        (None, None) => std::env::consts::ARCH.to_string(),
    }
}

fn decode_whole_stream(annexb: &[u8]) -> Result<(usize, u32, u32, u64), String> {
    let mut decoder = Decoder::new();
    let mut frames = 0usize;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut checksum = 0u64;
    for nal in NalIter::new(annexb) {
        decoder
            .decode_nal(nal.as_bytes())
            .map_err(|e| format!("decode_nal failed: {e}"))?;
        while let Some(f) = decoder.next_frame() {
            frames += 1;
            width = f.width;
            height = f.height;
            checksum = checksum.wrapping_add(u64::from(f.y[0]));
        }
    }
    decoder.flush();
    while let Some(f) = decoder.next_frame() {
        frames += 1;
        width = f.width;
        height = f.height;
        checksum = checksum.wrapping_add(u64::from(f.y[0]));
    }
    if frames == 0 {
        return Err("stream produced 0 frames".to_string());
    }
    Ok((frames, width, height, checksum))
}

fn main() {
    if cfg!(debug_assertions) {
        eprintln!("debug build: run with --release");
        std::process::exit(1);
    }
    let arg = std::env::args()
        .nth(1)
        .unwrap_or_else(|| ".cache/h264-conformance/synthetic_640x480".to_string());
    let path = resolve_bitstream(&arg).unwrap_or_else(|e| {
        eprintln!("bench error: {e}");
        std::process::exit(2);
    });
    let annexb = std::fs::read(&path).unwrap_or_else(|e| {
        eprintln!("bench error reading {}: {e}", Path::new(&path).display());
        std::process::exit(2);
    });

    // One full warm-up pass over the whole stream (AC-12).
    let (warm_frames, width, height, warm_sum) = decode_whole_stream(&annexb).unwrap_or_else(|e| {
        eprintln!("warm-up decode failed: {e}");
        std::process::exit(1);
    });

    // Timed decode over the whole stream (repeated 10 passes for stable timing).
    const PASSES: usize = 10;
    let start = Instant::now();
    let mut total_frames = 0usize;
    let mut checksum = warm_sum;
    for _ in 0..PASSES {
        let (f, w, h, s) = decode_whole_stream(&annexb).unwrap_or_else(|e| {
            eprintln!("timed decode failed: {e}");
            std::process::exit(1);
        });
        assert_eq!((f, w, h), (warm_frames, width, height));
        total_frames += f;
        checksum = checksum.wrapping_add(s);
    }
    let elapsed = start.elapsed().as_secs_f64();
    let total_pixels = (total_frames as f64) * (width as f64) * (height as f64);
    let mpixel_per_sec = (total_pixels / 1_000_000.0) / elapsed;
    let fps = (total_frames as f64) / elapsed;

    println!(
        "machine: {}\nstream: {} ({width}x{height}, {warm_frames} frames/pass, {PASSES} passes, checksum {checksum})\nelapsed: {:.4} s ({:.1} fps)\nrate: {:.2} Mpixel/s (floor: {MIN_MPIXEL_PER_SEC:.1} Mpixel/s)",
        machine_model(),
        path.display(),
        elapsed,
        fps,
        mpixel_per_sec
    );

    if mpixel_per_sec < MIN_MPIXEL_PER_SEC {
        eprintln!(
            "FAIL: decode rate {mpixel_per_sec:.2} Mpixel/s is below {MIN_MPIXEL_PER_SEC:.1} Mpixel/s"
        );
        std::process::exit(1);
    }
}
