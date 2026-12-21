//! Dev tool: report the dominant tone of a WAV recording and how long it has sound.
//! Usage: cargo run -p wisesip-audio --example wav_tone -- <file.wav>
//! Prints `dominant_hz=<n> active_ms=<n>`; exits 1 when the file cannot be read as WAV.

use std::process::ExitCode;
use wisesip_audio::{tone::analyze, wav};

fn main() -> ExitCode {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: wav_tone <file.wav>");
        return ExitCode::from(2);
    };
    let recording = std::fs::read(&path)
        .map_err(|e| e.to_string())
        .and_then(|bytes| wav::parse(&bytes).map_err(|e| e.to_string()));
    match recording {
        Ok(wav) => {
            let report = analyze(&wav.samples, wav.sample_rate);
            println!(
                "dominant_hz={} active_ms={}",
                report.dominant_hz, report.active_ms
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{path}: {e}");
            ExitCode::FAILURE
        }
    }
}
